//! Kn-dev spec p8/41's test map, R15 and R16: which tools each address has, and what the other
//! one's are answered with.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};

use super::*;
use crate::fixture::{self, Tenant};
use crate::transport::tests::budget_list;
use crate::transport::{Host, INVALID_PARAMS, LATEST, Rpc, Settings, Workspace, answer};

const ORIGIN: &str = "https://kelta.example";

fn settings(address: Address) -> Settings {
    Settings {
        address,
        workspace: Workspace {
            origin: ORIGIN.to_owned(),
            slug: "acme".to_owned(),
            ..Workspace::default()
        },
        ..Settings::default()
    }
}

async fn call(tenant: &Tenant, address: Address, tool: &str, arguments: Value) -> Value {
    let rpc = Rpc {
        id: json!(1),
        method: "tools/call".to_owned(),
        params: json!({"name": tool, "arguments": arguments}),
        version: LATEST,
    };
    answer(
        &rpc,
        tenant,
        &settings(address),
        "1.0.0",
        &crate::metrics::Metrics::global(),
        None,
        &Host::default(),
    )
    .await
}

fn names(address: Address, without: &[&str]) -> Vec<String> {
    budget_list(&settings(address), without, 1)
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

/// R15: no tool is forgotten, and each generated one is on its toolset's address.
#[test]
fn every_tool_is_on_an_address() {
    let mut on_both = 0;
    for tool in fixture::every_tool() {
        if automation::is_action_name(&tool) {
            assert!(Address::User.admits(&tool) && !Address::Admin.admits(&tool));
            continue;
        }
        let at = addresses(&tool);
        assert!(!at.is_empty(), "{tool} is on no address");
        on_both += usize::from(at.len() == 2);
        for address in Address::ALL {
            assert_eq!(address.admits(&tool), at.contains(&address), "{tool}");
        }
    }
    assert_eq!(on_both, 13);
    for (tool, _) in ADDRESSES {
        assert!(
            fixture::every_tool().iter().any(|t| t == tool),
            "{tool} is a tool"
        );
        assert_eq!(
            ADDRESSES.iter().filter(|(name, _)| name == tool).count(),
            1,
            "{tool} has one row"
        );
    }
    // Every toolset says its address.
    let doc: Value = serde_json::from_str(operations::TOOLSETS).unwrap();
    for toolset in doc["toolsets"].as_array().unwrap() {
        let name = toolset["name"].as_str().unwrap();
        assert!(TOOLSETS.contains_key(name), "{name}");
    }
    // The drafts are the admin address's, but for a report's share and schedule: their toolset is
    // everyday work, and the person approves them as any draft (kn-dev specs p11/02 R44, p11/06 R31).
    for draft in operations::DRAFTS.iter() {
        let everyday = ["draft_create_report_schedule", "draft_share_report"];
        let expected = if everyday.contains(&draft.draft_name.as_str()) {
            USER
        } else {
            ADMIN
        };
        assert_eq!(
            addresses(&draft.draft_name),
            expected,
            "{}",
            draft.draft_name
        );
    }
}

/// R15: the table fails closed.
#[test]
fn a_tool_no_row_names_is_on_neither() {
    for tool in [
        "",
        "no_such_tool",
        "draft_no_such_operation",
        "List_records",
    ] {
        assert!(addresses(tool).is_empty(), "{tool}");
        for address in Address::ALL {
            assert!(!address.admits(tool), "{tool}");
            assert_eq!(address.elsewhere(tool, &Workspace::default()), None);
        }
    }
}

/// R15: what both addresses have, so that setup work can look at data and the other way round.
#[test]
fn the_shared_tools() {
    let admin = names(Address::Admin, &[]);
    let shared: Vec<String> = names(Address::User, &[])
        .into_iter()
        .filter(|tool| admin.contains(tool))
        .collect();
    assert_eq!(
        shared,
        [
            "list_collections",
            "describe_collection",
            "list_records",
            "get_record",
            "show_view",
            "show_record",
            "view_request",
            "view_open",
            "describe_view_components",
            "describe_tool",
            "search",
            "get_me",
            "get_my_permissions",
        ]
    );
    for write in [
        "create_record",
        "update_record",
        "delete_record",
        "run_flow",
    ] {
        assert!(!admin.iter().any(|tool| tool == write), "{write}");
    }
    for setup in ["plan_config", "list_config_types", "seed_records"] {
        assert!(admin.iter().any(|tool| tool == setup), "{setup}");
    }
    assert!(!admin.iter().any(|tool| automation::is_action_name(tool)));
}

/// R16: the words tell nothing of the caller: a caller with every right, one with none and one
/// bound below the root read the same.
#[tokio::test]
async fn the_refusal_is_the_same_for_every_caller() {
    let whole = Tenant::new(fixture::rows());
    let mut rows = fixture::rows();
    rows.permissions = fixture::permissions(&[], &[]);
    let nobody = Tenant::new(rows);
    for (address, tool, url) in [
        (Address::User, "apply_config", "/acme/modules/kn-mcp/admin"),
        (
            Address::User,
            "draft_refresh_sandbox",
            "/acme/modules/kn-mcp/admin",
        ),
        (Address::Admin, "update_record", "/acme/modules/kn-mcp"),
        (Address::Admin, "list_approvals", "/acme/modules/kn-mcp"),
    ] {
        let one = call(&whole, address, tool, json!({})).await;
        let other = call(&nobody, address, tool, json!({})).await;
        assert_eq!(one, other, "{tool}");
        assert_eq!(one["error"]["code"], INVALID_PARAMS, "{one}");
        let message = one["error"]["message"].as_str().unwrap();
        assert!(message.starts_with("Unknown tool"), "{message}");
        assert!(message.contains(tool), "{message}");
        assert!(
            message.contains(&format!(" at {ORIGIN}{url}. ")),
            "{message}"
        );
        assert!(
            message.contains(address.other().server_title()),
            "{message}"
        );
        let below = Settings {
            reach: crate::tree::Reach::BELOW_ROOT,
            ..settings(address)
        };
        let rpc = Rpc {
            id: json!(1),
            method: "tools/call".to_owned(),
            params: json!({"name": tool, "arguments": {}}),
            version: LATEST,
        };
        let metrics = crate::metrics::Metrics::global();
        let bound = answer(&rpc, &whole, &below, "1", &metrics, None, &Host::default()).await;
        assert_eq!(bound, one, "{tool}");
    }
    // A name that is no packaged tool names no address: a module's action is a tenant's own.
    for tool in ["no_such_tool", "acme.refund"] {
        let refused = call(&whole, Address::Admin, tool, json!({})).await;
        assert_eq!(refused["error"]["message"], "Unknown tool", "{tool}");
    }
}

/// R16: nothing is read or written for a tool of the other address, whatever the caller may do.
#[tokio::test]
async fn a_refused_tool_sends_no_request() {
    let tenant = Tenant::new(fixture::rows());
    let mut refused = 0;
    for tool in fixture::every_tool() {
        for address in Address::ALL {
            if address.admits(&tool) {
                continue;
            }
            let answer = call(&tenant, address, &tool, fixture::arguments(&tool)).await;
            assert_eq!(answer["error"]["code"], INVALID_PARAMS, "{tool}: {answer}");
            assert!(tenant.take().is_empty(), "{tool}");
            refused += 1;
        }
    }
    assert!(refused > 150, "{refused}");
}

/// R16: a View reads only what a tool of its own address reads.
#[tokio::test]
async fn a_relay_of_the_other_addresss_operation_is_refused() {
    let tenant = Tenant::new(fixture::rows());
    let relay = |path: &str| json!({"method": "GET", "path": path});
    for home in Address::ALL {
        let mut relayed = Vec::new();
        for operation in operations::GENERATED.iter() {
            let path = operation.path.as_str();
            let plain = operation.method == http::Method::GET && !path.contains('{');
            if !plain || addresses(&operation.name) != [home] {
                continue;
            }
            let here = call(&tenant, home, view::VIEW_REQUEST, relay(path)).await;
            tenant.take();
            if here["result"]["isError"] == true {
                // A security area, or a gate this caller has not.
                continue;
            }
            relayed.push(path);
            let there = call(&tenant, home.other(), view::VIEW_REQUEST, relay(path)).await;
            assert_eq!(there["result"]["isError"], true, "{path}: {there}");
            let (_, sent) = tenant.take_parts();
            assert!(sent.is_empty(), "{path}: {sent:?}");
        }
        assert!(!relayed.is_empty(), "{home:?}");
    }
    // Records are read from either.
    for address in Address::ALL {
        let read = call(&tenant, address, view::VIEW_REQUEST, relay("/api/orders")).await;
        assert_ne!(read["result"]["isError"], true, "{read}");
    }
}
