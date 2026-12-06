"""scripts/apple_hygiene.py (kn-dev spec p8/02 R3, R4, R7, R55, R63; p8/03 R39, R41; p8/14 R8): each check fails on its own
fixture, negative on purpose, and the checkout passes."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import apple_hygiene as ah  # noqa: E402

PACKAGE = 'let package = Package(name: "KeltaKit", platforms: [.iOS("26.0"), .macOS("26.0")])\n'


class Hygiene(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.base = Path(self.dir.name)
        self.write('Package.swift', PACKAGE)
        self.write('Config/Base.xcconfig', 'PRODUCT_BUNDLE_IDENTIFIER = $(KN_BUNDLE_ID)\nDEVELOPMENT_TEAM = $(KN_DEVELOPMENT_TEAM)\nIPHONEOS_DEPLOYMENT_TARGET = 26.0\n')
        self.write('Sources/KeltaKit/Ports/Http.swift', 'import Foundation\n')

    def tearDown(self):
        self.dir.cleanup()

    def write(self, rel, text):
        path = self.base / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def test_current_tree_passes(self):
        self.assertEqual(ah.main([]), 0)

    def test_a_clean_fixture_passes(self):
        self.assertEqual(ah.check(self.base), [])

    # R7, R55: no bundle id, team id or tenant name in kn-apple.

    def test_a_literal_bundle_id_in_an_xcconfig_fails(self):
        self.write('Config/Release.xcconfig', 'PRODUCT_BUNDLE_IDENTIFIER = com.example.app\n')
        problems = ah.check(self.base)
        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith('R55: Config/Release.xcconfig:1 sets PRODUCT_BUNDLE_IDENTIFIER'), problems)

    def test_a_literal_team_in_the_project_fails(self):
        self.write('Kelta.xcodeproj/project.pbxproj', '\t\t\t\tDEVELOPMENT_TEAM = AB12CD34EF;\n')
        problems = ah.check(self.base)
        self.assertEqual(len(problems), 1)
        self.assertIn('DEVELOPMENT_TEAM to a literal (AB12CD34EF)', problems[0])

    def test_a_team_in_target_attributes_fails(self):
        self.write('Kelta.xcodeproj/project.pbxproj', '\t\t\t\t\t\tDevelopmentTeam = AB12CD34EF;\n')
        self.assertEqual(ah.check(self.base), ['R55: Kelta.xcodeproj/project.pbxproj names the team AB12CD34EF'])

    def test_a_conditional_literal_fails(self):
        self.write('Config/Debug.xcconfig', 'PRODUCT_BUNDLE_IDENTIFIER[sdk=macosx*] = com.example.mac\n')
        self.assertEqual(len(ah.check(self.base)), 1)

    def test_an_associated_domain_names_no_host(self):
        self.write('Config/App.entitlements', '<dict><key>com.apple.developer.associated-domains</key><array>'
                   '<string>applinks:$(KN_ASSOCIATED_HOST)</string><string>webcredentials:kelta.example</string></array></dict>')
        problems = ah.check(self.base)
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("webcredentials host 'kelta.example'", problems[0])

    def test_a_literal_push_environment_fails(self):
        self.write('Config/App.entitlements', '<dict><key>aps-environment</key><string>production</string></dict>')
        self.write('Config/Mac.entitlements', '<dict><key>com.apple.developer.aps-environment</key>\n<string>$(KN_APS_ENVIRONMENT)</string></dict>')
        problems = ah.check(self.base)
        self.assertEqual(problems, ["R55: Config/App.entitlements sets aps-environment to 'production'; use $(KN_APS_ENVIRONMENT)"])

    def test_a_local_xcconfig_is_not_checked(self):
        self.write('Config/Local.xcconfig', 'PRODUCT_BUNDLE_IDENTIFIER = com.example.mine\n')
        self.assertEqual(ah.check(self.base), [])

    def test_a_derived_variable_passes(self):
        self.write('Kelta.xcodeproj/project.pbxproj', '\t\t\t\tPRODUCT_BUNDLE_IDENTIFIER = "$(KN_BUNDLE_ID).uitests";\n')
        self.assertEqual(ah.check(self.base), [])

    def test_signing_material_fails(self):
        for name in ('AuthKey_ABC.p8', 'dist.p12', 'App.mobileprovision'):
            with self.subTest(name=name):
                self.write(f'Config/{name}', 'x')
                self.assertTrue(any(p.startswith(f'R55: Config/{name}') for p in ah.check(self.base)))
                (self.base / 'Config' / name).unlink()

    def test_a_committed_framework_fails(self):
        self.write('KnUiCore.xcframework/Info.plist', 'x')
        self.assertEqual(ah.check(self.base), ['R4: KnUiCore.xcframework/Info.plist is a framework build output; it is never committed'])

    # R3: deployment targets are iOS 26 and macOS 26.

    def test_a_lower_package_minimum_fails(self):
        self.write('Package.swift', 'platforms: [.iOS("18.0"), .macOS("26.0")]\n')
        self.assertEqual(ah.check(self.base), ['R3: Package.swift sets iOS 18.0; the minimum is 26.0'])

    def test_a_lower_project_target_fails(self):
        self.write('Config/Base.xcconfig', 'MACOSX_DEPLOYMENT_TARGET = 15.0\n')
        self.assertEqual(ah.check(self.base), ['R3: Config/Base.xcconfig:1 sets MACOSX_DEPLOYMENT_TARGET 15.0; the minimum is 26.0'])

    def test_a_lower_watch_minimum_fails(self):
        # Spec p8/02 W4: the watch is watchOS 26.
        self.write('Package.swift', 'platforms: [.iOS("26.0"), .macOS("26.0"), .watchOS("11.0")]\n')
        self.assertEqual(ah.check(self.base), ['R3: Package.swift sets watchOS 11.0; the minimum is 26.0'])
        self.write('Package.swift', 'platforms: [.iOS("26.0"), .macOS("26.0")]\n')
        self.write('Config/Watch.xcconfig', 'WATCHOS_DEPLOYMENT_TARGET = 10.0\n')
        self.assertEqual(ah.check(self.base), ['R3: Config/Watch.xcconfig:1 sets WATCHOS_DEPLOYMENT_TARGET 10.0; the minimum is 26.0'])

    # R63: the source guard.

    def test_a_keltakit_file_importing_javascriptcore_fails(self):
        self.write('Sources/KeltaKit/Engine.swift', 'import JavaScriptCore\n')
        self.assertEqual(ah.check(self.base), ['R63: Sources/KeltaKit/Engine.swift imports JavaScriptCore'])

    def test_webkit_outside_html_document_view_fails(self):
        self.write('Sources/KeltaKit/Views/RichText.swift', '@preconcurrency import WebKit\n')
        self.assertEqual(ah.check(self.base), [f'R63: Sources/KeltaKit/Views/RichText.swift imports WebKit; only {ah.HTML_DOCUMENT_VIEW} may'])

    def test_webkit_in_html_document_view_passes(self):
        self.write(ah.HTML_DOCUMENT_VIEW, 'import WebKit\n')
        self.assertEqual(ah.check(self.base), [])

    def test_json_serialization_in_keltakit_fails(self):
        self.write('Sources/KeltaKit/Views/Node.swift', 'let x = try JSONSerialization.jsonObject(with: data)\n')
        self.assertEqual(ah.check(self.base), ['R63: Sources/KeltaKit/Views/Node.swift uses JSONSerialization; the renderer never interprets data'])

    def test_json_decoder_outside_wire_fails_and_inside_passes(self):
        self.write('Sources/KeltaKit/Views/Node.swift', 'let v = try JSONDecoder().decode(View.self, from: data)\n')
        self.assertEqual(len(ah.check(self.base)), 1)
        (self.base / 'Sources/KeltaKit/Views/Node.swift').unlink()
        self.write('Sources/KeltaKit/Wire/ShellConfig.swift', 'let v = try JSONDecoder().decode(ShellConfig.self, from: data)\n')
        self.assertEqual(ah.check(self.base), [])

    def test_a_comment_naming_a_forbidden_api_passes(self):
        self.write('Sources/KeltaKit/Note.swift', '// never use JSONSerialization or import WebKit here\n')
        self.assertEqual(ah.check(self.base), [])

    def test_tests_may_read_json(self):
        self.write('Tests/KeltaKitTests/Support.swift', 'let x = try JSONSerialization.jsonObject(with: data)\n')
        self.assertEqual(ah.check(self.base), [])

    # p8/03 R39: no token in logs or URLs.

    def test_print_in_sources_keltakit_auth_fails(self):
        self.write('Sources/KeltaKit/Auth/WorkspaceAuth.swift', 'func f(t: String) { print(t) }\n')
        problems = ah.check(self.base)
        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith('R39: Sources/KeltaKit/Auth/WorkspaceAuth.swift logs'), problems)

    def test_every_logger_in_auth_fails(self):
        for text in ['debugPrint(x)', 'dump(x)', 'NSLog("%@", x)', 'os_log("x")', 'let l = Logger()', 'import os', 'import os.log']:
            self.write('Sources/KeltaKit/Auth/A.swift', text + '\n')
            self.assertEqual(len(ah.check(self.base)), 1, text)

    def test_print_outside_auth_and_a_method_named_print_pass(self):
        self.write('Sources/KeltaKit/Theme/A.swift', 'func f() { print("x") }\n')
        self.write('Sources/KeltaKit/Auth/B.swift', 'func f() { printer.print(x); blueprint(x) }\n')
        self.assertEqual(ah.check(self.base), [])

    def test_an_access_token_query_item_fails(self):
        for name in ['access_token', 'refresh_token', 'code_verifier']:
            self.write('App/A.swift', f'let q = URLQueryItem(name: "{name}", value: t)\n')
            problems = ah.check(self.base)
            self.assertEqual(problems, [f'R39: App/A.swift puts {name} in a URL query'])
        self.write('App/A.swift', 'let q = URLQueryItem(name: "state", value: s)\n')
        self.assertEqual(ah.check(self.base), [])

    def test_json_decoder_in_auth_passes(self):
        self.write('Sources/KeltaKit/Auth/Issuer.swift', 'let x = try JSONDecoder().decode(T.self, from: d)\nlet y = JSONSerialization.self\n')
        self.assertEqual(ah.check(self.base), [])

    # p8/03 R41: the fixture switch is Debug only.

    def test_kn_ui_test_auth_outside_if_debug_fails(self):
        self.write('App/KeltaApp.swift', 'let mode = env["KN_UI_TEST_AUTH"]\n')
        self.assertEqual(ah.check(self.base), ['R41: App/KeltaApp.swift:1 names KN_UI_TEST_AUTH or KeltaKitTesting outside an #if DEBUG block'])
        self.write('App/KeltaApp.swift', '#if DEBUG\nlet a = 1\n#else\nlet mode = env["KN_UI_TEST_AUTH"]\n#endif\n')
        self.assertEqual(len(ah.check(self.base)), 1)
        self.write('App/KeltaApp.swift', '#if !DEBUG\nlet mode = env["KN_UI_TEST_AUTH"]\n#endif\n')
        self.assertEqual(len(ah.check(self.base)), 1)

    def test_kn_ui_test_auth_and_the_testing_import_inside_if_debug_pass(self):
        self.write('App/KeltaApp.swift', '#if DEBUG\nimport KeltaKitTesting\n#endif\n#if DEBUG\n#if os(iOS)\nlet mode = env["KN_UI_TEST_AUTH"]\n#endif\n#endif\n')
        self.assertEqual(ah.check(self.base), [])

    def test_the_testing_import_outside_if_debug_fails(self):
        self.write('App/KeltaApp.swift', 'import KeltaKitTesting\n')
        self.assertEqual(len(ah.check(self.base)), 1)

    # R36: one source for the components' English.

    def test_the_apps_own_keys_over_the_bundled_messages_pass(self):
        self.write(ah.BUNDLED_MESSAGES, '{"blocks.detail.edit": "Edit", "blocks.list.groupCount": {"one": "{count} record", "other": "{count} records"}}\n')
        self.write(ah.RENDERER_STRINGS, '/* own */\n"blocks.native.openWindow" = "Open in New Window";\n"blocks.step.one" = "Step one";\n')
        self.assertEqual(ah.check(self.base), [])

    def test_a_repeated_message_fails(self):
        self.write(ah.BUNDLED_MESSAGES, '{"blocks.detail.edit": "Edit"}\n')
        self.write(ah.RENDERER_STRINGS, '"blocks.detail.edit" = "Edit";\n')
        self.assertEqual(ah.check(self.base), [f'R36: {ah.RENDERER_STRINGS} repeats blocks.detail.edit, which {ah.BUNDLED_MESSAGES} holds'])

    def test_a_repeated_plural_form_fails(self):
        self.write(ah.BUNDLED_MESSAGES, '{"blocks.list.groupCount": {"one": "{count} record", "other": "{count} records"}}\n')
        self.write(ah.RENDERER_STRINGS, '"blocks.list.groupCount.other" = "{count} records";\n')
        self.assertEqual(len(ah.check(self.base)), 1)

    def test_strings_without_the_bundled_messages_fail(self):
        self.write(ah.RENDERER_STRINGS, '"blocks.native.openWindow" = "Open in New Window";\n')
        self.assertEqual(ah.check(self.base), [f"R36: {ah.BUNDLED_MESSAGES} is missing; Renderer.strings holds only the app's own keys"])

    # p8/14 R8: the Lucide asset catalog equals the icon set.

    def icon_fixture(self, names, version='1.61.0'):
        self.write('icon-set.json', '{"lucide": "%s", "icons": [{"name": "house", "tags": []}], "aliases": {"home": "house"}, "flags": ["de"]}' % version)
        for name in names:
            self.write(f'{ah.LUCIDE_CATALOG}/{name}.imageset/{name}.svg', '<!-- @license lucide-static v1.61.0 - ISC -->\n<svg/>\n')

    def test_lucide_asset_catalog_equals_the_icon_set(self):
        self.icon_fixture(['house', 'home'])
        self.assertEqual(ah.check(self.base), [])

    def test_a_missing_or_extra_image_set_fails(self):
        self.icon_fixture(['house', 'stale'])
        self.assertEqual(ah.check(self.base), [
            f'R8: {ah.LUCIDE_CATALOG} lacks home; run python3 kn-apple/scripts/lucide-assets.py',
            f'R8: {ah.LUCIDE_CATALOG} holds stale, which the icon set does not',
        ])

    def test_an_image_set_of_another_lucide_version_fails(self):
        self.icon_fixture(['house', 'home'], version='1.62.0')
        self.assertEqual(len(ah.check(self.base)), 2)


if __name__ == '__main__':
    unittest.main()
