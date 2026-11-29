"""scripts/apple_hygiene.py (kn-dev spec p8/02 R3, R4, R7, R55, R63): each check fails on its own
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


if __name__ == '__main__':
    unittest.main()
