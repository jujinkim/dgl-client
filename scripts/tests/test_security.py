import copy
from datetime import date
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import audit_dependencies as audit


class AuditTests(unittest.TestCase):
    def package(self, scope='build'):
        return {'ecosystem': 'Maven', 'name': 'g:a', 'version': '2', 'artifacts': [],
                'usages': [{'scope': scope, 'module': ':', 'configuration': 'classpath', 'platform': 'build-host'}]}

    def exception(self):
        p = self.package()
        return dict(p, id='GHSA-example', reviewed='2026-10-01', recheck='2026-11-01', expires='2026-12-01',
                    reason='Fixture', evidence=['https://example.test/advisory'], conditions=['Fixture'])

    def test_selected_versions_only_and_scope_merge(self):
        packages = audit.combine([self.package(), self.package('test')])
        sent = []
        def request(url, data):
            sent.extend(data['queries'])
            return {'results': [{'vulns': [{'id': 'GHSA-example'}, {'id': 'GHSA-example'}]}]}
        findings = audit.query_osv(packages, request)
        self.assertEqual(['2'], [q['version'] for q in sent])
        self.assertEqual(1, len(findings))
        self.assertEqual({'build', 'test'}, {u['scope'] for u in findings[0]['usages']})

    def test_missing_result_and_error_fail(self):
        for response in [{'results': []}, {}, {'results': [{'error': 'failed'}]}, {'results': [None]},
                         {'results': [{'vulns': [{'modified': 'today'}]}]}, {'results': [{'next_page_token': 'more'}]}]:
            with self.subTest(response=response), self.assertRaises(ValueError):
                audit.query_osv([self.package()], lambda *args: response)

    def test_transport_error_propagates(self):
        def fail(*args):
            raise OSError('offline')
        with self.assertRaises(OSError):
            audit.query_osv([self.package()], fail)

    def test_runtime_exception_requires_blocker_and_exact_scope(self):
        e = self.exception()
        # A build-scope exception never covers a runtime use of the same version.
        with self.assertRaises(ValueError):
            audit.apply_exceptions([dict(self.package('runtime'), id=e['id'])], [e], date(2026, 10, 23))
        e['usages'][0]['scope'] = 'runtime'
        with self.assertRaisesRegex(ValueError, 'blockedBy'):
            audit.apply_exceptions([], [e], date(2026, 10, 23))
        e['blockedBy'] = 'upstream pins the affected version'
        findings = audit.apply_exceptions([dict(self.package('runtime'), id=e['id'])], [e], date(2026, 10, 23))
        self.assertEqual('excepted', findings[0]['status'])

    def test_expired_overlong_or_unsubstantiated_rejected(self):
        for change in [{'expires': '2026-10-22'}, {'expires': '2027-01-01'}, {'recheck': '2026-10-22'},
                       {'reason': ''}, {'evidence': []}, {'conditions': []}]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                audit.apply_exceptions([], [dict(self.exception(), **change)], date(2026, 10, 23))

    def test_precise_exception_and_uncovered_usage(self):
        e = self.exception()
        findings = audit.apply_exceptions([dict(self.package(), id=e['id'])], [e], date(2026, 10, 23))
        self.assertEqual('excepted', findings[0]['status'])
        findings[0]['usages'].append(dict(findings[0]['usages'][0], module=':another'))
        with self.assertRaises(ValueError):
            audit.apply_exceptions(findings, [e], date(2026, 10, 23))
        self.assertEqual('blocked', audit.apply_exceptions([dict(self.package(), id='different')], [e], date(2026, 10, 23))[0]['status'])

    def test_npm_nested_alias_and_dev_scope(self):
        lock = {'lockfileVersion': 3, 'packages': {'': {},
            'node_modules/a/node_modules/@scope/alias': {'name': '@scope/real', 'version': '1', 'dev': True,
                                                       'integrity': 'sha512-test', 'resolved': 'https://example.test/pkg'}}}
        p = audit.npm_packages(lock)[0]
        self.assertEqual('@scope/real', p['name'])
        self.assertEqual('build', p['usages'][0]['scope'])
        del lock['packages']['node_modules/a/node_modules/@scope/alias']['name']
        self.assertEqual('@scope/alias', audit.npm_packages(lock)[0]['name'])

    def test_cargo_scopes_and_unaudited_source(self):
        registry = 'registry+https://github.com/rust-lang/crates.io-index'
        def dep(pkg, *kinds):
            return {'pkg': pkg, 'dep_kinds': [{'kind': k} for k in kinds]}
        def package(name, kind='lib', source=registry):
            return {'id': name, 'name': name, 'version': '1.0.0', 'source': source, 'targets': [{'kind': [kind]}]}
        metadata = {'workspace_members': ['app'], 'packages': [
            package('app', source=None), package('rt'), package('bd'), package('dv'), package('shared'),
            package('derive', 'proc-macro'), package('syn')],
            'resolve': {'nodes': [
                {'id': 'app', 'deps': [dep('rt', None), dep('bd', 'build'), dep('dv', 'dev'), dep('derive', None)]},
                {'id': 'rt', 'deps': [dep('shared', None)]}, {'id': 'bd', 'deps': [dep('shared', None)]},
                {'id': 'derive', 'deps': [dep('syn', None)]},
                {'id': 'dv', 'deps': []}, {'id': 'shared', 'deps': []}, {'id': 'syn', 'deps': []}]}}
        runtime = audit.cargo_tree_packages('app v1.0.0 (/repo/app)\nrt v1.0.0\nshared v1.0.0\nshared v1.0.0 (*)\n')
        self.assertEqual({('app', '1.0.0'), ('rt', '1.0.0'), ('shared', '1.0.0')}, runtime)
        packages = audit.cargo_packages(metadata, {'linux': runtime, 'android': {('shared', '1.0.0')}})
        targets = {p['name']: {u['platform'] for u in p['usages']} for p in packages}
        self.assertEqual({'linux'}, targets['rt'])
        self.assertEqual({'linux', 'android'}, targets['shared'])
        scopes = {p['name']: p['usages'][0]['scope'] for p in packages}
        self.assertEqual({'rt': 'runtime', 'shared': 'runtime', 'bd': 'build', 'dv': 'test',
                          'derive': 'build', 'syn': 'build'}, scopes)
        self.assertEqual({'crates.io'}, {p['ecosystem'] for p in packages})
        # A package outside every shipped target's runtime graph is still audited, as build scope.
        self.assertEqual('build', {p['name']: p['usages'][0]['scope'] for p in audit.cargo_packages(metadata, {})}['rt'])
        metadata['packages'][3]['source'] = 'git+https://example.test/dv'
        with self.assertRaisesRegex(ValueError, 'Unaudited Cargo source'):
            audit.cargo_packages(metadata, {'linux': runtime})

    def test_empty_inventory_rejected(self):
        import tempfile
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'inventory.json'
            for data in [{}, {'schema': 1, 'complete': True, 'packages': [], 'inputs': {}}]:
                path.write_text(json.dumps(data), encoding="utf-8")
                with self.assertRaises(ValueError):
                    audit.load_inventory(path)

    def test_failed_audit_replaces_prior_success_and_preserves_diagnostic(self):
        import tempfile
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'artifacts').mkdir()
            (root / 'web').mkdir()
            (root / 'web/package-lock.json').write_text('{}', encoding='utf-8')
            report = root / 'artifacts/dependency-audit.json'
            # Both a broken inventory and unavailable OSV must fail closed and
            # leave a collectable report, never the preceding successful audit.
            for stage, failure in (('load_inventory', ValueError('Incomplete dependency inventory')),
                                   ('query_osv', OSError('OSV offline'))):
                report.write_text('{"complete": true, "status": "passed"}', encoding='utf-8')
                with patch.object(audit, 'ROOT', root), patch.object(sys, 'argv', ['audit']), \
                     patch.object(audit, 'context', return_value={'commit': 'a' * 40}), \
                     patch.object(audit, 'load_inventory', return_value=[self.package()]), \
                     patch.object(audit, 'cargo_inventory', return_value=[]), \
                     patch.object(audit, 'npm_packages', return_value=[]), \
                     patch.object(audit, stage, side_effect=failure):
                    self.assertEqual(1, audit.main())
                result = json.loads(report.read_text(encoding='utf-8'))
                self.assertFalse(result['complete'])
                self.assertEqual('failed', result['status'])
                self.assertEqual(str(failure), result['error'])


class LicenseTests(unittest.TestCase):
    def test_missing_license_and_native_notices_rejected(self):
        import verify_licenses as licenses
        package = AuditTests().package('runtime')
        for registry in [{'schema': 1, 'packages': [], 'native': []},
                         {'schema': 1, 'packages': [dict(package, licenses=[], evidence=[])], 'native': []}]:
            with self.assertRaises(ValueError):
                licenses.verify([package], registry)

    def test_missing_or_modified_license_file_rejected(self):
        import verify_licenses as licenses
        import tempfile
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            record = {'path': 'LICENSE', 'sha256': '0' * 64}
            with self.assertRaises(ValueError):
                licenses.check_file(record, root)
            (root / 'LICENSE').write_text('Modified license', encoding="utf-8")
            with self.assertRaises(ValueError):
                licenses.check_file(record, root)


class InventoryTests(unittest.TestCase):
    def test_reference_dependency_scopes_and_incomplete_graph(self):
        import tempfile
        import hashlib
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'build.gradle.kts').write_text('fixture', encoding="utf-8")
            graphs = [{'module': m, 'configuration': c, 'platform': 'android', 'scope': 'runtime', 'edges': []}
                      for m, c in sorted(audit.REQUIRED_GRAPHS)]
            for graph in graphs:
                if (graph['module'], graph['configuration']) in audit.UTP_GRAPHS:
                    graph.update(platform='build-host', scope='test')
            reference = {'module': ':app', 'configuration': 'referenceTest', 'platform': 'host-desktop',
                         'scope': 'runtime', 'edges': [{'to': 'com.hierynomus:sshj:0.40.0'}]}
            graphs.append(reference)
            package = {'ecosystem': 'Maven', 'name': 'com.hierynomus:sshj', 'version': '0.40.0',
                       'artifacts': [{'name': 'sshj.jar', 'sha256': 'a'*64}],
                       'usages': [dict(reference, selected='com.hierynomus:sshj:0.40.0')]}
            data = {'schema': 1, 'complete': True, 'packages': [package], 'graphs': graphs,
                    'inputs': {'build.gradle.kts': hashlib.sha256(b'fixture').hexdigest()}}
            path = root / 'inventory.json'
            path.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, 'Retired JVM dependency'):
                audit.load_inventory(path, root)
            reference['scope'] = package['usages'][0]['scope'] = 'test'
            path.write_text(json.dumps(data), encoding="utf-8")
            self.assertEqual(1, len(audit.load_inventory(path, root)))
            host = next(g for g in graphs if g['configuration'] == 'unified-test-platform-core')
            host['scope'] = 'runtime'
            path.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, 'Android test host'):
                audit.load_inventory(path, root)
            host['scope'] = 'test'
            graphs.remove(host)
            path.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, 'Missing required'):
                audit.load_inventory(path, root)
            graphs.insert(0, host)
            data['graphs'].pop()
            path.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaises(ValueError):
                audit.load_inventory(path, root)


class LintTests(unittest.TestCase):
    def test_summary_reports_earliest_deadlines_from_reviews(self):
        import verify_lint as lint
        self.assertEqual(lint.summary(0, []), 'Lint: 0 exact diagnostics reviewed')
        reviews = [{'recheck': '2027-01-15', 'expires': '2027-01-20'},
                   {'recheck': '2027-01-10', 'expires': '2027-01-30'}]
        self.assertEqual(lint.summary(2, reviews),
                         'Lint: 2 exact diagnostics reviewed, next recheck 2027-01-10, earliest expiry 2027-01-20')

    def test_changed_and_expired_diagnostics_fail(self):
        import verify_lint as lint
        import xml.etree.ElementTree as ET
        import hashlib
        report = ET.fromstring('<issues><issue id="Review" severity="Warning" message="fixed"><location file="/root/source.kt"/></issue></issues>')
        review = {'id': 'Review', 'messageSha256': hashlib.sha256(b'fixed').hexdigest(), 'locationSuffix': 'source.kt',
                  'reviewed': '2026-10-23', 'recheck': '2026-11-22', 'expires': '2026-12-22',
                  'reason': 'Fixture', 'evidence': ['source.kt'], 'condition': 'Fixture'}
        self.assertEqual(1, lint.verify(report, [review], date(2026, 10, 23)))
        with self.assertRaisesRegex(ValueError, 'Duplicate'):
            lint.verify(report, [review, review], date(2026, 10, 23))
        with self.assertRaisesRegex(ValueError, 'overdue'):
            lint.verify(report, [review], date(2026, 11, 23))
        with self.assertRaises(ValueError):
            lint.verify(report, [review], date(2026, 12, 23))
        report.find('issue/location').set('file', '/root/othersource.kt')
        with self.assertRaisesRegex(ValueError, 'Unreviewed'):
            lint.verify(report, [review], date(2026, 10, 23))
        report.find('issue/location').set('file', r'C:\root\source.kt')
        self.assertEqual(1, lint.verify(report, [review], date(2026, 10, 23)))
        report.find('issue').set('message', 'new warning')
        with self.assertRaises(ValueError):
            lint.verify(report, [review], date(2026, 10, 23))


if __name__ == '__main__':
    unittest.main()
