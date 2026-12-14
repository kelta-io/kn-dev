#![allow(clippy::unwrap_used)]

use super::*;
use crate::principals::ObjectGrant;

fn grants(collection: &str, actions: &[RecordAction]) -> Grants {
    Grants {
        objects: vec![ObjectGrant {
            collection: collection.to_owned(),
            actions: actions.to_vec(),
        }],
        ..Grants::default()
    }
}

fn install(module_id: &str, grants: Grants, enabled: bool) -> Install {
    Install {
        module_id: module_id.to_owned(),
        grants,
        enabled,
    }
}

const WRITE: [RecordAction; 3] = [RecordAction::Create, RecordAction::Edit, RecordAction::Delete];

/// Kn-dev spec p4/13 C3: at install and at upgrade (the same check over the new version's grants)
/// a second writer is a blocker at its object grant, naming the first by module id; a reader, a
/// module with no grant on the collection and the writer's own upgrade pass.
#[test]
fn one_entitlements_writer() {
    let other = [install("alpha", grants(ENTITLEMENTS, &WRITE), true)];
    // Install or upgrade of a second writer: refused, at its index, with meta.writer.
    let declared = Grants {
        objects: vec![
            ObjectGrant {
                collection: "notes".into(),
                actions: vec![RecordAction::Read],
            },
            ObjectGrant {
                collection: ENTITLEMENTS.into(),
                actions: vec![RecordAction::Read, RecordAction::Create],
            },
        ],
        ..Grants::default()
    };
    let found = one_writer("beta", &declared, &other);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].code, WRITER_CONFLICT);
    assert_eq!(found[0].pointer.as_deref(), Some("/permissions/objects/1"));
    assert_eq!(found[0].meta.as_ref().unwrap()["writer"], "alpha");
    // A reader of the collection is no writer, and a module without a grant on it is fine.
    assert!(one_writer("beta", &grants(ENTITLEMENTS, &[RecordAction::Read]), &other).is_empty());
    assert!(one_writer("beta", &grants("notes", &WRITE), &other).is_empty());
    // The writer's own upgrade: its old row is not another install.
    assert!(one_writer("alpha", &grants(ENTITLEMENTS, &WRITE), &other).is_empty());
    // Nobody else writes: any module may.
    let readers = [install("alpha", grants(ENTITLEMENTS, &[RecordAction::Read]), true)];
    assert!(one_writer("beta", &declared, &readers).is_empty());
    // Several other writers: the first by module id is named, so the answer is stable.
    let several = [
        install("zed", grants(ENTITLEMENTS, &WRITE), true),
        install("alpha", grants(ENTITLEMENTS, &WRITE), true),
    ];
    assert_eq!(
        one_writer("beta", &declared, &several)[0].meta.as_ref().unwrap()["writer"],
        "alpha"
    );
}

/// Kn-dev spec p4/13 C3: a disabled writer still blocks (its rows still grant); the rule never
/// looks at `enabled`.
#[test]
fn disabled_writer_still_blocks() {
    let disabled = [install("alpha", grants(ENTITLEMENTS, &WRITE), false)];
    assert!(!disabled[0].enabled);
    let found = one_writer("beta", &grants(ENTITLEMENTS, &[RecordAction::Edit]), &disabled);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].code, WRITER_CONFLICT);
}

/// Kn-dev spec p9/11 R15: one writer for member and node entitlements together.
#[test]
fn node_entitlements_share_the_one_writer() {
    let members = [install("alpha", grants(ENTITLEMENTS, &WRITE), true)];
    let found = one_writer("beta", &grants(NODE_ENTITLEMENTS, &WRITE), &members);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].code, WRITER_CONFLICT);
    let nodes = [install(
        "alpha",
        grants(NODE_ENTITLEMENTS, &[RecordAction::Create]),
        false,
    )];
    assert_eq!(one_writer("beta", &grants(ENTITLEMENTS, &WRITE), &nodes).len(), 1);
    assert!(one_writer("alpha", &grants(NODE_ENTITLEMENTS, &WRITE), &nodes).is_empty());
}
