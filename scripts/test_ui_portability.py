"""scripts/ui_portability.py (kn-dev spec ops/ui-portability R1–R3, R11, R14, R15): each check fails
on its own fixture, negative on purpose, and the checkout passes."""
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ui_portability as up  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
ACTIONS = ['shell.api-tokens', 'shell.density', 'shell.impersonate', 'shell.profile', 'shell.sign-out', 'shell.switch-assignment', 'shell.switch-workspace', 'shell.theme-mode']
MENU_SCHEMA = {'$defs': {'item': {'properties': {'action': {'enum': ACTIONS}}}}}


def entry(key, placements=('view',), surface='runtime', renderers=('web',), props=None):
    record = {
        'key': key,
        'placements': list(placements),
        'propsSchema': {'type': 'object', 'additionalProperties': False, 'properties': props or {}},
    }
    if surface is not None:
        record['surface'] = surface
    if renderers is not None:
        record['renderers'] = list(renderers)
    return record


def manifest(view=(), route=(), slot=(), actions=(), renderer='web', menu=ACTIONS):
    return {
        'renderer': renderer,
        'components': {'record-action': list(actions), 'route': list(route), 'slot': list(slot), 'view': list(view)},
        'menuActions': list(menu),
    }


class Coverage(unittest.TestCase):
    def check(self, records, manifests):
        return up.check({'records': records}, manifests, MENU_SCHEMA)

    def test_current_tree_passes(self):
        self.assertEqual(up.main([]), 0)

    def test_a_fixture_with_equal_sets_passes(self):
        records = [entry('kn.stack'), entry('kn.record-list', placements=('route', 'view'))]
        self.assertEqual(self.check(records, {'web': manifest(view=['kn.record-list', 'kn.stack'], route=['kn.record-list'])}), [])

    def test_claimed_key_missing_from_manifest_fails(self):
        problems = self.check([entry('kn.stack')], {'web': manifest()})
        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith('R14a: kn.stack claims web for view'), problems)

    def test_claimed_key_missing_from_one_placement_fails(self):
        records = [entry('kn.record-list', placements=('route', 'view'))]
        problems = self.check(records, {'web': manifest(view=['kn.record-list'])})
        self.assertEqual(problems, ['R14a: kn.record-list claims web for route, but the web manifest lacks it there'])

    def test_unclaimed_manifest_key_fails(self):
        problems = self.check([], {'web': manifest(slot=['kn.action-button'])})
        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith('R14b: the web manifest lists kn.action-button for slot'), problems)

    def test_a_manifest_missing_a_menu_action_fails(self):
        problems = self.check([entry('kn.stack')], {'web': manifest(view=['kn.stack'], menu=[a for a in ACTIONS if a != 'shell.density'])})
        self.assertEqual(problems, ['R14c: the web manifest lacks the ui-menus action shell.density'])

    # Spec p8/02 R16, C7: the apple renderer's manifest is kn-apple/catalog/renderer-apple.json.

    def test_an_unclaimed_renderers_manifest_may_lack_menu_actions(self):
        manifests = {'web': manifest(view=['kn.stack']), 'apple': manifest(renderer='apple', menu=['shell.theme-mode'])}
        self.assertEqual(self.check([entry('kn.stack')], manifests), [])

    def test_from_its_first_claim_a_renderer_needs_every_menu_action(self):
        records = [entry('kn.stack', renderers=('web', 'apple'))]
        manifests = {'web': manifest(view=['kn.stack']), 'apple': manifest(view=['kn.stack'], renderer='apple', menu=['shell.theme-mode'])}
        problems = self.check(records, manifests)
        self.assertEqual(problems, [f'R14c: the apple manifest lacks the ui-menus action {a}' for a in ACTIONS if a != 'shell.theme-mode'])

    def test_an_apple_claim_passes_with_renderer_apple_json(self):
        records = [entry('kn.stack', renderers=('web', 'apple'))]
        manifests = {'web': manifest(view=['kn.stack']), 'apple': manifest(view=['kn.stack'], renderer='apple')}
        self.assertEqual(self.check(records, manifests), [])

    def test_an_apple_claim_missing_from_renderer_apple_json_fails(self):
        records = [entry('kn.stack', renderers=('web', 'apple')), entry('kn.alert', renderers=('web', 'apple'))]
        manifests = {'web': manifest(view=['kn.alert', 'kn.stack']), 'apple': manifest(view=['kn.stack'], renderer='apple')}
        problems = self.check(records, manifests)
        self.assertEqual(problems, ['R14a: kn.alert claims apple for view, but the apple manifest lacks it there'])

    def test_an_apple_manifest_key_not_claimed_fails(self):
        manifests = {'web': manifest(view=['kn.stack']), 'apple': manifest(view=['kn.stack'], renderer='apple')}
        problems = self.check([entry('kn.stack')], manifests)
        self.assertEqual(problems, ['R14b: the apple manifest lists kn.stack for view, but its descriptor does not claim apple there'])

    def test_the_checkout_reads_the_apple_manifest(self):
        self.assertEqual(up.MANIFESTS['apple'], ROOT / 'kn-apple/catalog/renderer-apple.json')
        apple = json.loads(up.MANIFESTS['apple'].read_text())
        self.assertEqual(apple['renderer'], 'apple')

    def test_claim_of_a_renderer_without_a_manifest_fails(self):
        records = [entry('kn.stack', renderers=('web', 'apple'))]
        problems = self.check(records, {'web': manifest(view=['kn.stack'])})
        self.assertEqual(problems, ['R14d: renderer apple has no manifest (it needs kn-apple/catalog/renderer-apple.json), but kn.stack claim it'])

    # Spec p8/02 W1, W5: the watch companion's renderer.

    def test_a_watch_claim_needs_renderer_watch_json(self):
        """› a watch claim needs renderer-watch.json"""
        self.assertEqual(up.MANIFESTS['watch'], ROOT / 'kn-apple/catalog/renderer-watch.json')
        records = [entry('kn.stack', renderers=('web', 'apple', 'watch'))]
        manifests = {'web': manifest(view=['kn.stack']), 'apple': manifest(view=['kn.stack'], renderer='apple')}
        problems = self.check(records, manifests)
        self.assertEqual(problems, ['R14d: renderer watch has no manifest (it needs kn-apple/catalog/renderer-watch.json), but kn.stack claim it'])

    def test_a_watch_claim_passes_with_renderer_watch_json_and_no_menu_actions(self):
        records = [entry('kn.stack', renderers=('web', 'apple', 'watch'))]
        manifests = {
            'web': manifest(view=['kn.stack']),
            'apple': manifest(view=['kn.stack'], renderer='apple'),
            'watch': manifest(view=['kn.stack'], renderer='watch', menu=[]),
        }
        self.assertEqual(self.check(records, manifests), [])

    def test_a_watch_manifest_key_not_claimed_fails(self):
        manifests = {'web': manifest(view=['kn.stack']), 'watch': manifest(view=['kn.stack'], renderer='watch', menu=[])}
        problems = self.check([entry('kn.stack')], manifests)
        self.assertEqual(problems, ['R14b: the watch manifest lists kn.stack for view, but its descriptor does not claim watch there'])

    def test_watch_in_required_renderers_is_refused(self):
        """› watch in required-renderers is refused"""
        def definitions(enum):
            schema = {'type': 'array', 'items': {'type': 'string', 'enum': enum}}
            return {'records': [{'key': 'ui.portability.required-renderers', 'schema': schema}]}

        self.assertEqual(up.required_renderer_problems(definitions(['web', 'apple'])), [])
        self.assertEqual(
            up.required_renderer_problems(definitions(['web', 'apple', 'watch'])),
            ['W1: ui.portability.required-renderers admits watch, but the watch is never a required renderer'],
        )
        self.assertEqual(up.required_renderer_problems({'records': []}), ['W1: ui.portability.required-renderers is not defined'])
        checkout = json.loads(up.SETTING_DEFINITIONS.read_text())
        self.assertEqual(up.required_renderer_problems(checkout), [])

    def test_a_native_renderer_with_its_manifest_is_checked_the_same_way(self):
        records = [entry('kn.stack', renderers=('web', 'apple')), entry('kn.page')]
        manifests = {'web': manifest(view=['kn.page', 'kn.stack']), 'apple': manifest(view=['kn.page', 'kn.stack'], renderer='apple')}
        problems = self.check(records, manifests)
        self.assertEqual(problems, ['R14b: the apple manifest lists kn.page for view, but its descriptor does not claim apple there'])

    def test_a_code_only_descriptor_claims_nothing(self):
        records = [entry('kn.badge', placements=(), surface=None, renderers=None)]
        self.assertEqual(self.check(records, {'web': manifest()}), [])

    def test_menu_actions_read_from_the_real_schema(self):
        schema = json.loads((ROOT / 'kn-protocol/schemas/ui/ui-menu-items.v1.schema.json').read_text())
        self.assertEqual(up.menu_actions(schema), ACTIONS)


class Lint(unittest.TestCase):
    def test_runtime_prop_named_style_fails(self):
        records = [entry('kn.card', props={'style': {'type': 'string'}})]
        self.assertEqual(up.lint_problems(records), ['R15: kn.card is runtime, but its prop style is named style: use tokens, not CSS or HTML'])

    def test_runtime_nested_prop_named_html_fails(self):
        props = {'rows': {'type': 'array', 'items': {'type': 'object', 'properties': {'html': {'type': 'string'}}}}}
        problems = up.lint_problems([entry('kn.list', props=props)])
        self.assertEqual(len(problems), 1)
        self.assertIn('rows[].html', problems[0])

    def test_runtime_prop_named_class_name_fails(self):
        props = {'look': {'type': 'object', 'properties': {'className': {'type': 'string'}}}}
        self.assertEqual(len(up.lint_problems([entry('kn.card', props=props)])), 1)

    def test_code_only_class_name_passes(self):
        record = entry('kn.badge', placements=(), surface=None, renderers=None, props={'className': {'type': 'string'}})
        self.assertEqual(up.lint_problems([record]), [])

    def test_authoring_class_name_passes(self):
        record = entry('kn.builder', surface='authoring', props={'className': {'type': 'string'}})
        self.assertEqual(up.lint_problems([record]), [])


class Descriptor(unittest.TestCase):
    def test_descriptor_without_surface_fails(self):
        record = entry('kn.stack', surface=None)
        self.assertEqual(up.descriptor_problems([record]), ['R1: kn.stack is placed, so it needs surface and renderers'])

    def test_descriptor_without_renderers_fails(self):
        self.assertEqual(len(up.descriptor_problems([entry('kn.stack', renderers=None)])), 1)

    def test_code_only_with_surface_fails(self):
        record = entry('kn.badge', placements=(), surface='runtime')
        self.assertEqual(up.descriptor_problems([record]), ['R1: kn.badge is code only, so it has no surface or renderers'])

    def test_renderers_without_web_fail(self):
        problems = up.descriptor_problems([entry('kn.stack', renderers=('apple',))])
        self.assertEqual(problems, ['R2: kn.stack: renderers must be unique and hold web'])

    def test_authoring_with_apple_fails(self):
        problems = up.descriptor_problems([entry('kn.builder', surface='authoring', renderers=('web', 'apple'))])
        self.assertEqual(problems, ['R2: kn.builder is authoring, so it is drawn by web only'])

    def test_setup_bundle_not_authoring_fails(self):
        record = dict(entry('kn.builder'), bundle='setup')
        self.assertEqual(up.descriptor_problems([record]), ['R3: kn.builder ships in the setup bundle, so it is authoring'])

    def test_a_shell_setup_page_may_be_authoring_without_the_bundle(self):
        self.assertEqual(up.descriptor_problems([entry('shell.setup-page', surface='authoring')]), [])

    def test_the_schema_states_the_same_conditions(self):
        schema = json.loads((ROOT / 'kn-protocol/schemas/ui/component.v1.schema.json').read_text())
        conditions = {json.dumps(c['if'], sort_keys=True): c['then'] for c in schema['allOf']}
        setup = {'required': ['bundle'], 'properties': {'bundle': {'const': 'setup'}}}
        authoring = {'required': ['surface'], 'properties': {'surface': {'const': 'authoring'}}}
        self.assertEqual(conditions[json.dumps(setup, sort_keys=True)], {'required': ['surface'], 'properties': {'surface': {'const': 'authoring'}}})
        self.assertEqual(conditions[json.dumps(authoring, sort_keys=True)], {'required': ['renderers'], 'properties': {'renderers': {'const': ['web']}}})
        self.assertEqual(schema['properties']['renderers']['contains'], {'const': 'web'})


if __name__ == '__main__':
    unittest.main()


class WebFont(unittest.TestCase):
    """Kn-dev spec ops/ui-ledger R8: no web font in the web sources."""

    def test_font_face_and_font_hosts_are_refused(self):
        problems = up.web_font_problems([
            ('a.css', '@font-face { font-family: X; src: url(x.woff2); }'),
            ('b.html', '<link href="https://fonts.googleapis.com/css2?family=Inter">'),
            ('c.css', 'body { font-family: var(--kn-font-sans); }'),
        ])
        self.assertEqual(len(problems), 2)
        self.assertTrue(problems[0].startswith('R8: a.css'))

    def test_the_checkout_has_no_web_font(self):
        self.assertEqual(up.web_font_problems(up.source_files()), [])
