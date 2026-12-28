//! Drawers (kn-dev spec p8/28): a `kn.drawer` node and the core-composed create panel are dialog
//! targets drawn as a side panel. The core owns whether one is open, the question before unsaved
//! work is lost (R8), the address (R10–R14) and the composed panel (R15–R19); a renderer draws
//! `dialog {presentation: "drawer", size}` and sends `$close`.
//!
//! - **Open** is the node's `openState` entry (a non-empty string), else the dialog set an
//!   `openDialog` action fills; the composed panel is [`Drawers::panel`]. At most one is open
//!   ([`Controller::sync_drawers`] runs in every reconcile: a newcomer replaces the open one).
//! - **Address** (R13, R14a): only a session whose `open` carried a `query` ([`Controller::addressed`])
//!   has one. An open or replacement is a `routeQuery` effect with `panel` and `panelValue` only,
//!   history `push`; a close is `pop` (the host goes back when the entry is its own, else replaces);
//!   one drawer replacing another is `replace` with `panel` present. An address change the core did
//!   not cause is [`Controller::address_changed`].

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::{Controller, Env, Io, PendingKind, Resolved};
use crate::check::{RefKind, binding_refs, source_inputs};
use crate::json::{is_binding, object, str_of};
use crate::values::value_problem;

/// The composed create panel's drawer node (R15).
pub(crate) const PANEL: &str = "$drawer";
/// The composed create panel's form node.
pub(crate) const PANEL_FORM: &str = "$drawer-form";
/// A composed panel's address is `panel=action:<name>` (R18).
const ACTION_PREFIX: &str = "action:";

/// The drawer layer of one controller.
#[derive(Debug, Clone, Default)]
pub(crate) struct Drawers {
    /// The ids of the view's `kn.drawer` nodes.
    pub(crate) nodes: BTreeSet<String>,
    /// The drawer the address last showed: its `panel` and `panelValue`.
    open: Option<(String, Option<String>)>,
    /// The composed create panel while it is open.
    panel: Option<Panel>,
    /// What waits on the user's answer to the unsaved question.
    pending: Option<Waiting>,
    /// What waits for an inline edit's save to answer, before any question.
    held: Option<Held>,
    /// A `panel=action:<name>` address waiting for its record page (R18): `(name, record id)`.
    wanted: Option<(String, String)>,
}

/// An open composed create panel.
#[derive(Debug, Clone)]
pub(crate) struct Panel {
    /// The `kn.record-detail` node whose action opened it.
    pub(crate) detail: String,
    /// The record action's name.
    pub(crate) action: String,
    /// The parent record's id.
    pub(crate) record: String,
}

/// A composed panel ready to open: its two nodes are built.
#[derive(Debug, Clone)]
pub(crate) struct PanelSpec {
    pub(crate) panel: Panel,
    pub(crate) drawer: Value,
    pub(crate) form: Value,
}

#[derive(Debug, Clone)]
enum Opening {
    Node { id: String, value: Option<String> },
    Panel(Box<PanelSpec>),
}

/// The blocks a move would close or restart.
#[derive(Debug, Clone)]
pub(crate) enum Scope {
    /// Those inside a drawer.
    Drawer(String),
    /// Those bound to a selection entry.
    Selection(String),
    /// Those in a split view's detail slot, or bound to its selection.
    Detail(String),
}

/// A move held while an inline edit saves (p8/28 R8a): the answer decides whether it goes on.
#[derive(Debug, Clone)]
struct Held {
    scope: Scope,
    name: String,
    waiting: Waiting,
}

#[derive(Debug, Clone)]
enum Waiting {
    Close(String),
    Open(Opening),
    /// A selection write that would restart blocks holding unsaved input (p8/30 R14).
    Select {
        state: String,
        value: Value,
    },
    /// A pager's step (p8/30 R14), asked before its page turn.
    Step {
        pager: String,
        position: u64,
        /// The row at `position` when the user stepped, when the page held it.
        row: Option<String>,
    },
    /// A change of the split list's state that would drop its record pane's input (p8/36 R29).
    Leave {
        list: String,
        leaving: crate::models::record_list_views::Leaving,
    },
    /// Another inline edit of the detail block `detail`, whose open one holds unsaved text (p8/28
    /// R8b): the shown field to open.
    Edit {
        detail: String,
        shown: Value,
    },
}

impl Controller {
    pub(crate) fn is_drawer(&self, node: &str) -> bool {
        node == PANEL || self.drawers.nodes.contains(node)
    }

    fn open_state_of(&self, node: &str) -> Option<&str> {
        self.node(node)
            .and_then(|node| node.get("props"))
            .and_then(|props| str_of(props, "openState"))
            .filter(|state| !state.is_empty())
    }

    /// The text an `openState` entry holds now, when it is a non-empty string.
    fn state_text(&self, node: &str) -> Option<String> {
        let state = self.open_state_of(node)?;
        self.state
            .get(state)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    }

    /// R3: open while `openState` is a non-empty string; without it, while an action opened it.
    pub(crate) fn drawer_open(&self, node: &str) -> bool {
        if node == PANEL {
            return self.drawers.panel.is_some();
        }
        if self.open_state_of(node).is_some() {
            return self.state_text(node).is_some();
        }
        self.dialogs.contains(node)
    }

    /// A drawer's width (R1), `md` by default.
    pub(crate) fn drawer_size(&self, node: &str) -> &'static str {
        match self
            .node(node)
            .and_then(|node| node.get("props"))
            .and_then(|props| str_of(props, "size"))
        {
            Some("sm") => "sm",
            Some("lg") => "lg",
            _ => "md",
        }
    }

    /// The composed panel's drawer node while it is open (the projection appends it).
    pub(crate) fn panel_node(&self) -> Option<Value> {
        self.drawers.panel.as_ref()?;
        self.node(PANEL).cloned()
    }

    /// Whether `node` is the composed create panel's form or inside it (R15: it reads nothing from
    /// the page's query).
    pub(crate) fn in_panel(&self, node: &str) -> bool {
        node == PANEL_FORM || node == PANEL
    }

    /// The drawer that holds `node`, when there is one.
    pub(crate) fn drawer_of(&self, node: &str) -> Option<String> {
        let mut current = node;
        for _ in 0..crate::check::MAX_WALK_DEPTH {
            let (parent, _) = self.parent_of(current)?;
            if self.is_drawer(parent) {
                return Some(parent.to_owned());
            }
            current = parent;
        }
        None
    }

    fn open_ids(&self) -> Vec<String> {
        let mut open: Vec<String> = self
            .drawers
            .nodes
            .iter()
            .filter(|id| self.drawer_open(id))
            .cloned()
            .collect();
        if self.drawers.panel.is_some() {
            open.push(PANEL.to_owned());
        }
        open
    }

    /// The address of an open drawer: `panel` and `panelValue`.
    fn address_of(&self, node: &str) -> (String, Option<String>) {
        match (&self.drawers.panel, node) {
            (Some(panel), PANEL) => (
                format!("{ACTION_PREFIX}{}", panel.action),
                Some(panel.record.clone()),
            ),
            _ => (node.to_owned(), self.state_text(node)),
        }
    }

    // ---- R8: unsaved work ----

    /// R8: a form inside with a non-empty `dirty` set, an inline edit whose value differs from the
    /// record's, or a line-grid row draft with changed fields.
    pub(crate) fn unsaved(&self, drawer: &str) -> bool {
        self.unsaved_where(|node| self.within(node, drawer))
    }

    /// The same, over the mounted blocks `includes` names.
    fn unsaved_where(&self, includes: impl Fn(&str) -> bool) -> bool {
        self.block_nodes()
            .iter()
            .any(|node| includes(node) && (self.edit_unsaved(node) || self.input_unsaved(node)))
    }

    /// An inline edit whose value differs from the record's.
    fn edit_unsaved(&self, node: &str) -> bool {
        self.local(node, "editing")
            .filter(|editing| editing.is_object())
            .is_some_and(|editing| editing["value"] != editing["original"])
    }

    /// A form's changed fields or lines, or a grid row draft's.
    fn input_unsaved(&self, node: &str) -> bool {
        self.local_len(node, "dirty") > 0
            || self.local_len(node, "dirtyLines") > 0
            || self
                .local(node, "draft")
                .filter(|draft| draft.is_object())
                .is_some_and(|draft| {
                    draft["dirty"]
                        .as_array()
                        .is_some_and(|dirty| !dirty.is_empty())
                })
    }

    // ---- p8/28 R8a: an inline edit that is being saved ----

    fn in_scope(&self, scope: &Scope, node: &str) -> bool {
        match scope {
            Scope::Drawer(drawer) => self.within(node, drawer),
            Scope::Selection(state) => self
                .bound_to(state)
                .iter()
                .any(|each| each == node || self.within(node, each)),
            Scope::Detail(split) => {
                self.in_detail(split, node)
                    || self
                        .block_props(split)
                        .and_then(|props| props.get("selectionState")?.as_str())
                        .is_some_and(|state| {
                            self.in_scope(&Scope::Selection(state.to_owned()), node)
                        })
            }
        }
    }

    /// Whether every unsaved input in `scope` is an inline edit whose save is in flight.
    fn only_saving(&self, scope: &Scope) -> bool {
        let mut saving = false;
        for node in self.block_nodes() {
            if !self.in_scope(scope, &node) {
                continue;
            }
            if self.input_unsaved(&node) {
                return false;
            }
            if self.edit_unsaved(&node) {
                if !crate::models::record_detail::is_saving(self, &node) {
                    return false;
                }
                saving = true;
            }
        }
        saving
    }

    /// An inline save starts: a move held by an earlier one that never answered is dropped.
    pub(crate) fn inline_save_starts(&mut self) {
        if let Some(held) = self.drawers.held.take()
            && self.only_saving(&held.scope)
        {
            self.drawers.held = Some(held);
        }
    }

    /// An inline save of `node` was answered. The move it held goes on, waits for another save, or
    /// asks when input is still unsaved; `shown` (the refusal is at the field or in the conflict
    /// dialog) drops it, since the user is needed there.
    pub(crate) fn inline_save_answered(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        node: &str,
        shown: bool,
    ) {
        let Some(held) = self.drawers.held.take() else {
            return;
        };
        if !self.in_scope(&held.scope, node) {
            self.drawers.held = Some(held);
            return;
        }
        if shown {
            return;
        }
        if self.unsaved_where(|each| self.in_scope(&held.scope, each)) {
            self.ask_named(io, held.name, held.scope, held.waiting);
        } else {
            self.carry_out(io, env, held.waiting);
        }
    }

    // ---- p8/30 R14: a change of selection ----

    /// The nodes whose props read the state entry `state`, directly or through a source: a change
    /// of it starts them again.
    fn bound_to(&self, state: &str) -> Vec<String> {
        self.nodes
            .iter()
            .filter(|(_, node)| {
                node.get("props")
                    .is_some_and(|props| self.reads_state(props, state, &mut BTreeSet::new()))
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn reads_state(&self, value: &Value, state: &str, seen: &mut BTreeSet<String>) -> bool {
        if is_binding(value) {
            return binding_refs(value).iter().any(|item| match item.kind {
                RefKind::State => item.name == state,
                RefKind::Source => {
                    seen.insert(item.name.clone())
                        && source_inputs(self.source_map().get(&item.name))
                            .iter()
                            .any(|(input, _)| self.reads_state(input, state, seen))
                }
                _ => false,
            });
        }
        match value {
            Value::Object(members) => members
                .values()
                .any(|member| self.reads_state(member, state, seen)),
            Value::Array(items) => items.iter().any(|item| self.reads_state(item, state, seen)),
            _ => false,
        }
    }

    /// Whether a change of the selection `state` would drop unsaved input.
    pub(crate) fn selection_unsaved(&self, state: &str) -> bool {
        let bound = self.bound_to(state);
        self.unsaved_where(|node| {
            bound
                .iter()
                .any(|each| each == node || self.within(node, each))
        })
    }

    /// Whether `each` is in the detail slot of the split view `split`.
    fn in_detail(&self, split: &str, each: &str) -> bool {
        let mut current = each;
        for _ in 0..crate::check::MAX_WALK_DEPTH {
            match self.parent_of(current) {
                Some((parent, slot)) if parent == split => return slot == "detail",
                Some((parent, _)) => current = parent,
                None => return false,
            }
        }
        false
    }

    /// Whether the detail slot of the split view `node` holds unsaved input, or a block bound to
    /// its selection does: Back would drop it (R14a).
    pub(crate) fn detail_unsaved(&self, node: &str, props: &Map<String, Value>) -> bool {
        self.unsaved_where(|each| self.in_detail(node, each))
            || props
                .get("selectionState")
                .and_then(Value::as_str)
                .is_some_and(|state| self.selection_unsaved(state))
    }

    /// A list row choice: the selection is written, after the question when it would drop input.
    pub(crate) fn choose(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        list: &str,
        state: &str,
        value: Value,
    ) {
        if self.state_value(state) == Some(&value) || !self.selection_unsaved(state) {
            self.write_state(io, state, value);
            return;
        }
        let name = self.title_of(list, env);
        self.ask_named(
            io,
            name,
            Scope::Selection(state.to_owned()),
            Waiting::Select {
                state: state.to_owned(),
                value,
            },
        );
    }

    /// The split view's Back, after the question when the detail holds input.
    pub(crate) fn back(&mut self, io: &mut Io, env: &Env<'_>, split: &str, state: &str) {
        let props = self.block_props(split).cloned().unwrap_or_default();
        if !self.detail_unsaved(split, &props) {
            self.write_state(io, state, Value::Null);
            return;
        }
        let name = self.title_of(split, env);
        self.ask_named(
            io,
            name,
            Scope::Detail(split.to_owned()),
            Waiting::Select {
                state: state.to_owned(),
                value: Value::Null,
            },
        );
    }

    /// A pager's step held behind the question.
    pub(crate) fn ask_step(
        &mut self,
        io: &mut Io,
        name: String,
        state: &str,
        pager: &str,
        (position, row): (u64, Option<String>),
    ) {
        self.ask_named(
            io,
            name,
            Scope::Selection(state.to_owned()),
            Waiting::Step {
                pager: pager.to_owned(),
                position,
                row,
            },
        );
    }

    /// A change of the split list's state held behind the question.
    pub(crate) fn ask_leaving(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        list: &str,
        leaving: crate::models::record_list_views::Leaving,
    ) {
        let name = self.title_of(super::split::SPLIT, env);
        self.ask_named(
            io,
            name,
            Scope::Detail(super::split::SPLIT.to_owned()),
            Waiting::Leave {
                list: list.to_owned(),
                leaving,
            },
        );
    }

    /// A node's title as the question names it: its `title` or `detailLabel` prop.
    fn title_of(&self, node: &str, env: &Env<'_>) -> String {
        let props = self.node(node).and_then(|node| node.get("props"));
        ["title", "detailLabel"]
            .iter()
            .find_map(|name| props.and_then(|props| props.get(*name)))
            .map(|title| match self.resolve(title, env) {
                Resolved::Value(Value::String(text)) => text,
                _ => String::new(),
            })
            .unwrap_or_default()
    }

    fn local_len(&self, node: &str, name: &str) -> usize {
        self.local(node, name)
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    }

    fn within(&self, node: &str, ancestor: &str) -> bool {
        let mut current = node;
        for _ in 0..crate::check::MAX_WALK_DEPTH {
            match self.parent_of(current) {
                Some((parent, _)) if parent == ancestor => return true,
                Some((parent, _)) => current = parent,
                None => return false,
            }
        }
        false
    }

    fn ask(&mut self, io: &mut Io, env: &Env<'_>, drawer: &str, waiting: Waiting) {
        let title = self.title_of(drawer, env);
        self.ask_named(io, title, Scope::Drawer(drawer.to_owned()), waiting);
    }

    /// Asks before `waiting` drops the unsaved input in `scope`; while that input is only an
    /// inline edit being saved, `waiting` is held for the save's answer instead (p8/28 R8a). A
    /// later move takes the place of a held one.
    fn ask_named(&mut self, io: &mut Io, title: String, scope: Scope, waiting: Waiting) {
        self.drawers.held = None;
        if self.only_saving(&scope) {
            self.drawers.held = Some(Held {
                scope,
                name: title,
                waiting,
            });
            return;
        }
        self.prompt_unsaved(io, title, waiting);
    }

    /// Asks before the inline edit `shown` of `detail` takes the place of the open one, whose text
    /// is not saved (p8/28 R8b).
    pub(crate) fn ask_next_edit(&mut self, io: &mut Io, open: String, detail: &str, shown: Value) {
        self.prompt_unsaved(
            io,
            open,
            Waiting::Edit {
                detail: detail.to_owned(),
                shown,
            },
        );
    }

    fn prompt_unsaved(&mut self, io: &mut Io, title: String, waiting: Waiting) {
        let prompt = object([
            ("testId", Value::from("unsaved")),
            ("title", Value::from("blocks.unsaved.title")),
            ("name", Value::from(title)),
            ("confirm", Value::from("blocks.unsaved.discard")),
            ("cancel", Value::from("blocks.unsaved.keep")),
        ]);
        let pending = PendingKind::Confirm {
            controller: self.id,
            run: 0,
            record: Some(object([("$unsaved", Value::Bool(true))])),
            input: Value::Null,
        };
        if io.confirm(self.session, prompt, pending).is_some() {
            self.drawers.pending = Some(waiting);
        }
    }

    /// The answer to the unsaved question: Discard carries out what waited, Keep leaves it.
    pub(crate) fn unsaved_answered(&mut self, io: &mut Io, env: &Env<'_>, yes: bool) {
        let Some(waiting) = self.drawers.pending.take() else {
            return;
        };
        if yes {
            self.carry_out(io, env, waiting);
        }
    }

    fn carry_out(&mut self, io: &mut Io, env: &Env<'_>, waiting: Waiting) {
        match waiting {
            Waiting::Close(id) => self.shut(io, &id),
            Waiting::Open(opening) => {
                for id in self.open_ids() {
                    self.shut(io, &id);
                }
                self.apply(io, opening);
            }
            Waiting::Select { state, value } => {
                self.write_state(io, &state, value);
            }
            Waiting::Step {
                pager,
                position,
                row,
            } => {
                crate::models::record_pager::go(self, io, env, &pager, position, row.as_deref());
            }
            Waiting::Leave { list, leaving } => {
                crate::models::record_list_views::left(self, io, env, &list, leaving);
            }
            Waiting::Edit { detail, shown } => {
                crate::models::record_detail::open_edit(self, io, env, &detail, &shown);
            }
        }
    }

    // ---- close and open ----

    /// A user's close (`$close`: button, Escape, outside click, back gesture): a drawer holding
    /// unsaved work asks first (R8).
    pub(crate) fn user_close(&mut self, io: &mut Io, env: &Env<'_>, node: &str) {
        if !self.is_drawer(node) {
            self.close_dialog(io, node);
            return;
        }
        if !self.drawer_open(node) {
            return;
        }
        if self.unsaved(node) {
            self.ask(io, env, node, Waiting::Close(node.to_owned()));
        } else {
            self.shut(io, node);
        }
    }

    /// Closes a drawer by the core's own write: `openState` `null`, the dialog set, or the panel.
    pub(crate) fn shut(&mut self, io: &mut Io, node: &str) {
        if node == PANEL {
            self.drawers.panel = None;
            self.nodes.remove(PANEL);
            self.nodes.remove(PANEL_FORM);
            self.parents.remove(PANEL_FORM);
        } else if let Some(state) = self.open_state_of(node).map(str::to_owned) {
            self.replace_state(&state, Value::Null);
        } else {
            self.dialogs.remove(node);
        }
        self.changed(io);
    }

    /// Closes the composed panel after its form saved (R16, R20), with no question.
    pub(crate) fn close_drawer(&mut self, io: &mut Io, node: &str) {
        self.shut(io, node);
    }

    fn apply(&mut self, io: &mut Io, opening: Opening) {
        let address = match opening {
            Opening::Node { id, value } => {
                if let (Some(state), Some(value)) =
                    (self.open_state_of(&id).map(str::to_owned), &value)
                {
                    self.replace_state(&state, Value::from(value.as_str()));
                } else if self.open_state_of(&id).is_none() {
                    self.dialogs.insert(id.clone());
                }
                (id, value)
            }
            Opening::Panel(spec) => {
                let PanelSpec {
                    panel,
                    drawer,
                    form,
                } = *spec;
                let address = (
                    format!("{ACTION_PREFIX}{}", panel.action),
                    Some(panel.record.clone()),
                );
                self.nodes.insert(PANEL.to_owned(), drawer);
                self.nodes.insert(PANEL_FORM.to_owned(), form);
                self.parents.insert(
                    PANEL_FORM.to_owned(),
                    (PANEL.to_owned(), "children".to_owned()),
                );
                self.drawers.panel = Some(panel);
                address
            }
        };
        self.changed(io);
        self.announce(io, Some(address));
    }

    /// Opens the composed create panel (R15); an open drawer with unsaved work asks first (R5, R8).
    pub(crate) fn open_panel(&mut self, io: &mut Io, env: &Env<'_>, spec: PanelSpec) {
        if self.drawers.panel.as_ref().is_some_and(|panel| {
            panel.action == spec.panel.action && panel.record == spec.panel.record
        }) {
            return;
        }
        self.request_open(io, env, Opening::Panel(Box::new(spec)));
    }

    fn request_open(&mut self, io: &mut Io, env: &Env<'_>, opening: Opening) {
        let open = self.open_ids();
        if let Some(current) = open
            .iter()
            .find(|id| !matches!(&opening, Opening::Node { id: new, .. } if new == *id))
            && self.unsaved(current)
        {
            self.ask(io, env, current, Waiting::Open(opening));
            return;
        }
        for id in open {
            if !matches!(&opening, Opening::Node { id: new, .. } if *new == id) {
                self.shut(io, &id);
            }
        }
        self.apply(io, opening);
    }

    // ---- reconcile ----

    /// Runs in every reconcile: a deep-linked composed panel opens once its page reads (R18), a
    /// drawer opened or closed by a write or an action changes the address (R10), and a second
    /// open one replaces the first (R5), after the unsaved question (R8).
    pub(crate) fn sync_drawers(&mut self, io: &mut Io, env: &Env<'_>) {
        self.open_wanted_panel(io, env);
        let open = self.open_ids();
        let prev = self.drawers.open.as_ref().map(|(id, _)| id.clone());
        let fresh: Vec<String> = open
            .iter()
            .filter(|id| prev.as_ref() != Some(*id))
            .cloned()
            .collect();
        if open.is_empty() {
            self.announce(io, None);
            return;
        }
        if fresh.is_empty() {
            let now = self.address_of(&open[0]);
            self.announce(io, Some(now));
            return;
        }
        let new = fresh[0].clone();
        for other in &fresh[1..] {
            self.shut(io, other);
        }
        let old: Vec<String> = open
            .iter()
            .filter(|id| prev.as_ref() == Some(*id))
            .cloned()
            .collect();
        if let Some(current) = old.first().filter(|current| self.unsaved(current)) {
            // R5, R8: put the newcomer back and ask; Discard opens it again.
            let (_, value) = self.address_of(&new);
            let current = current.clone();
            self.shut(io, &new);
            self.ask(
                io,
                env,
                &current,
                Waiting::Open(Opening::Node { id: new, value }),
            );
            return;
        }
        for id in old {
            self.shut(io, &id);
        }
        let now = self.address_of(&new);
        self.announce(io, Some(now));
    }

    /// The address now shows `now`: a `routeQuery` effect when it changed (R13).
    fn announce(&mut self, io: &mut Io, now: Option<(String, Option<String>)>) {
        let history = match (&self.drawers.open, &now) {
            (None, None) => return,
            (Some(before), Some(after)) if before == after => return,
            (None, Some(_)) => "push",
            (Some(_), None) => "pop",
            (Some(_), Some(_)) => "replace",
        };
        self.drawers.open.clone_from(&now);
        let mut query = Map::new();
        if let Some((panel, value)) = now {
            query.insert("panel".to_owned(), Value::from(panel));
            if let Some(value) = value {
                query.insert("panelValue".to_owned(), Value::from(value));
            }
        }
        self.query.remove("panel");
        self.query.remove("panelValue");
        self.query.extend(query.clone());
        if self.addressed && !self.preview {
            io.route_query_history(self.session, query, history);
        }
    }

    // ---- the address ----

    /// R11: the drawer an address names, or `None` (unknown panel, not a drawer, a `panelValue` that
    /// does not fit the entry's schema, or one on a drawer without `openState`).
    fn address_target(&self, query: &Map<String, Value>) -> Option<(String, Option<String>)> {
        let panel = query
            .get("panel")?
            .as_str()
            .filter(|panel| !panel.is_empty())?;
        let value = query
            .get("panelValue")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty());
        if let Some(name) = panel.strip_prefix(ACTION_PREFIX) {
            return Some((format!("{ACTION_PREFIX}{name}"), Some(value?.to_owned())));
        }
        if !self.drawers.nodes.contains(panel) {
            return None;
        }
        match (self.open_state_of(panel), value) {
            (Some(state), Some(value)) => {
                let schema = self.state_schemas.get(state)?;
                value_problem(&self.patterns, schema, &Value::from(value))
                    .is_none()
                    .then(|| (panel.to_owned(), Some(value.to_owned())))
            }
            (None, None) => Some((panel.to_owned(), None)),
            _ => None,
        }
    }

    /// At `open`: the session's query opens its drawer (R11).
    pub(crate) fn address_opened(&mut self, io: &mut Io) {
        let query = self.query.clone();
        match self.address_target(&query) {
            Some((panel, value)) if panel.starts_with(ACTION_PREFIX) => {
                self.drawers.wanted = Some((
                    panel[ACTION_PREFIX.len()..].to_owned(),
                    value.unwrap_or_default(),
                ));
            }
            Some((panel, value)) => {
                self.drawers.open = Some((panel.clone(), value.clone()));
                self.apply_quietly(io, &panel, value);
            }
            None => {}
        }
    }

    fn apply_quietly(&mut self, io: &mut Io, panel: &str, value: Option<String>) {
        if let (Some(state), Some(value)) = (self.open_state_of(panel).map(str::to_owned), &value) {
            self.replace_state(&state, Value::from(value.as_str()));
        } else if self.open_state_of(panel).is_none() {
            self.dialogs.insert(panel.to_owned());
        }
        self.changed(io);
    }

    /// R14: the address changed and the core did not cause it. The query was taken by the session;
    /// the drawer follows it, unless unsaved work holds it open (the address is restored).
    pub(crate) fn address_changed(&mut self, io: &mut Io, env: &Env<'_>) {
        let query = self.query.clone();
        let target = self.address_target(&query);
        let current = self.drawers.open.clone();
        if target == current {
            return;
        }
        let composed = |id: &str| id.starts_with(ACTION_PREFIX);
        match (&current, target) {
            (Some((id, _)), None) => {
                let id = if composed(id) {
                    PANEL.to_owned()
                } else {
                    id.clone()
                };
                if self.unsaved(&id) {
                    self.restore_address(io);
                    self.ask(io, env, &id, Waiting::Close(id.clone()));
                } else {
                    self.drawers.open = None;
                    self.shut(io, &id);
                }
            }
            (current, Some((panel, value))) => {
                if composed(&panel) {
                    // A composed panel needs its record page: it opens once that reads.
                    if let Some(name) = panel.strip_prefix(ACTION_PREFIX) {
                        self.drawers.wanted = Some((name.to_owned(), value.unwrap_or_default()));
                    }
                    return;
                }
                let open = current.as_ref().map(|(id, _)| {
                    if composed(id) {
                        PANEL.to_owned()
                    } else {
                        id.clone()
                    }
                });
                if let Some(open) = open.filter(|open| self.unsaved(open)) {
                    self.restore_address(io);
                    self.ask(
                        io,
                        env,
                        &open,
                        Waiting::Open(Opening::Node { id: panel, value }),
                    );
                    return;
                }
                for id in self.open_ids() {
                    self.shut(io, &id);
                }
                self.drawers.open = Some((panel.clone(), value.clone()));
                self.apply_quietly(io, &panel, value);
            }
            (None, None) => {}
        }
    }

    /// R14: Back closed a drawer that holds unsaved work: the address is put back as it was.
    fn restore_address(&mut self, io: &mut Io) {
        let Some((panel, value)) = self.drawers.open.clone() else {
            return;
        };
        let mut query = Map::new();
        query.insert("panel".to_owned(), Value::from(panel));
        if let Some(value) = value {
            query.insert("panelValue".to_owned(), Value::from(value));
        }
        self.query.remove("panel");
        self.query.remove("panelValue");
        self.query.extend(query.clone());
        if self.addressed && !self.preview {
            io.route_query_history(self.session, query, "push");
        }
    }

    /// R18: a deep link to a composed panel opens it once its record page has read the record and
    /// the action shows; when the page has read and it does not, the address is ignored.
    fn open_wanted_panel(&mut self, io: &mut Io, env: &Env<'_>) {
        let Some((name, record)) = self.drawers.wanted.clone() else {
            return;
        };
        match crate::models::record_actions::panel_for_address(self, env, &name, &record) {
            None => {}
            Some(None) => self.drawers.wanted = None,
            Some(Some(spec)) => {
                self.drawers.wanted = None;
                self.drawers.open = Some((format!("{ACTION_PREFIX}{name}"), Some(record.clone())));
                self.apply_quietly_panel(io, spec);
            }
        }
    }

    fn apply_quietly_panel(&mut self, io: &mut Io, spec: PanelSpec) {
        let PanelSpec {
            panel,
            drawer,
            form,
        } = spec;
        self.nodes.insert(PANEL.to_owned(), drawer);
        self.nodes.insert(PANEL_FORM.to_owned(), form);
        self.parents.insert(
            PANEL_FORM.to_owned(),
            (PANEL.to_owned(), "children".to_owned()),
        );
        self.drawers.panel = Some(panel);
        self.changed(io);
    }

    /// The composed panel that is open, for the page it belongs to.
    pub(crate) fn open_panel_of(&self) -> Option<&Panel> {
        self.drawers.panel.as_ref()
    }
}
