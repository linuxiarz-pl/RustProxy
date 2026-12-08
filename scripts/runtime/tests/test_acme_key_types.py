"""Offline regression tests for ACME certificate key selection and safe migration."""
from __future__ import annotations

import json
from pathlib import Path
import sys
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import acme_provider as worker


class CertificateKeyTests(unittest.TestCase):
    def issue_request(self, **overrides):
        request = {
            "certificate_id": "site",
            "provider": "http01",
            "email": "ops@example.org",
            "domains": ["example.org"],
            "agree_tos": True,
            "confirm_production": True,
            "environment": "production",
        }
        request.update(overrides)
        return request

    def renewal_request(self, **overrides):
        request = {"action": "renew", "certificate_id": "site", "provider": "http01",
                   "environment": "production", "cert_file": "acme-old.pem", "key_file": "acme-old.key"}
        request.update(overrides)
        return request

    def test_issue_defaults_to_p256_and_passes_explicit_curve(self):
        value = worker.validate(self.issue_request())
        self.assertEqual(value["certificate_key_type"], "ecdsa_p256")
        command = worker.certbot_command(value, Path("/tmp/profile"), Path("/tmp/nothing"), ["certbot"])
        self.assertEqual(command[command.index("--key-type") + 1], "ecdsa")
        self.assertEqual(command[command.index("--elliptic-curve") + 1], "secp256r1")
        self.assertIn("--keep-until-expiring", command)
        self.assertNotIn("--force-renewal", command)

    def test_issue_p384_and_force_for_changed_profile(self):
        value = worker.validate(self.issue_request(certificate_key_type="ecdsa_p384"))
        command = worker.certbot_command(value, Path("/tmp/profile"), Path("/tmp/nothing"), ["certbot"], True)
        self.assertEqual(command[command.index("--elliptic-curve") + 1], "secp384r1")
        self.assertIn("--force-renewal", command)
        self.assertIn("--new-key", command)
        self.assertNotIn("--keep-until-expiring", command)

    def test_issue_rsa_2048_uses_rsa_flags_not_ecdsa_curve(self):
        value = worker.validate(self.issue_request(certificate_key_type="rsa_2048"))
        for force in (False, True):
            with self.subTest(force=force):
                command = worker.certbot_command(value, Path("/tmp/profile"), Path("/tmp/nothing"), ["certbot"], force)
                self.assertEqual(command[command.index("--key-type") + 1], "rsa")
                self.assertEqual(command[command.index("--rsa-key-size") + 1], "2048")
                self.assertNotIn("--elliptic-curve", command)
                self.assertEqual("--new-key" in command, force)

    def test_reject_bad_key_type_without_affecting_tsig_field(self):
        for bad in ("rsa", "rsa_256", "rsa_1024", "ECDSA P-384", "secp384r1", "ecdsa_p384;echo", None, True, 384, [], {}):
            with self.subTest(bad=bad), self.assertRaisesRegex(worker.AcmeError, "acme.invalid_certificate_key_type"):
                worker.validate(self.issue_request(certificate_key_type=bad))
        self.assertEqual(worker.validate(self.issue_request(certificate_key_type="ecdsa_p384"))["certificate_key_type"],
                         "ecdsa_p384")
        self.assertEqual(worker.validate(self.issue_request(certificate_key_type="rsa_2048"))["certificate_key_type"],
                         "rsa_2048")

    def test_renewal_change_requires_force_and_no_dry_run(self):
        for kwargs in ({"certificate_key_type": "rsa_2048", "change_key_type": True},
                       {"certificate_key_type": "rsa_2048", "change_key_type": True, "force": True, "dry_run": True},
                       {"change_key_type": True, "force": True}):
            with self.subTest(kwargs=kwargs), self.assertRaises(worker.AcmeError):
                worker.renewal_request(self.renewal_request(**kwargs))
        value = worker.renewal_request(self.renewal_request(
            change_key_type=True, force=True, certificate_key_type="ecdsa_p384"))
        command = worker.renew_command(value, Path("/tmp/profile"), ["certbot"])
        self.assertEqual(command[command.index("--elliptic-curve") + 1], "secp384r1")
        self.assertIn("--new-key", command)
        self.assertIn("--force-renewal", command)

    def test_switch_to_rsa_2048_forces_new_key_on_renewal(self):
        request = self.renewal_request(change_key_type=True, force=True, certificate_key_type="rsa_2048")
        command = worker.renew_command(worker.renewal_request(request), Path("/tmp/profile"), ["certbot"])
        self.assertEqual(command[command.index("--key-type") + 1], "rsa")
        self.assertEqual(command[command.index("--rsa-key-size") + 1], "2048")
        self.assertNotIn("--elliptic-curve", command)
        self.assertIn("--new-key", command)
        self.assertIn("--force-renewal", command)

    def test_routine_renewal_enforces_selected_curve(self):
        value = worker.renewal_request(self.renewal_request(certificate_key_type="ecdsa_p384"))
        command = worker.renew_command(value, Path("/tmp/profile"), ["certbot"])
        self.assertEqual(command[command.index("--key-type") + 1], "ecdsa")
        self.assertEqual(command[command.index("--elliptic-curve") + 1], "secp384r1")
        self.assertNotIn("--force-renewal", command)
        self.assertNotIn("--new-key", command)

    def test_routine_rsa_2048_renewal_preserves_algorithm(self):
        request = self.renewal_request(certificate_key_type="rsa_2048")
        command = worker.renew_command(worker.renewal_request(request), Path("/tmp/profile"), ["certbot"])
        self.assertEqual(command[command.index("--key-type") + 1], "rsa")
        self.assertEqual(command[command.index("--rsa-key-size") + 1], "2048")
        self.assertNotIn("--elliptic-curve", command)
        self.assertNotIn("--force-renewal", command)
        self.assertNotIn("--new-key", command)

    def test_legacy_profile_keeps_existing_curve_for_regular_renewal(self):
        value = worker.renewal_request(self.renewal_request())
        command = worker.renew_command(value, Path("/tmp/profile"), ["certbot"])
        self.assertNotIn("--elliptic-curve", command)
        self.assertNotIn("--key-type", command)
        self.assertNotIn("--new-key", command)

    def test_forced_renewal_rotates_private_key_without_changing_curve(self):
        for key_type, expected in [(None, None), ("ecdsa_p256", "secp256r1"),
                                   ("ecdsa_p384", "secp384r1"), ("rsa_2048", None)]:
            kwargs = {"force": True}
            if key_type:
                kwargs["certificate_key_type"] = key_type
            command = worker.renew_command(worker.renewal_request(self.renewal_request(**kwargs)),
                                           Path("/tmp/profile"), ["certbot"])
            with self.subTest(key_type=key_type):
                self.assertIn("--force-renewal", command)
                self.assertIn("--new-key", command)
                if expected:
                    self.assertEqual(command[command.index("--elliptic-curve") + 1], expected)
                elif key_type == "rsa_2048":
                    self.assertEqual(command[command.index("--key-type") + 1], "rsa")
                    self.assertEqual(command[command.index("--rsa-key-size") + 1], "2048")
                    self.assertNotIn("--elliptic-curve", command)
                else:
                    self.assertNotIn("--elliptic-curve", command)

    def test_dry_run_uses_requested_curve_without_key_rotation_or_deploy(self):
        value = worker.renewal_request(self.renewal_request(certificate_key_type="ecdsa_p384", dry_run=True))
        command = worker.renew_command(value, Path("/tmp/profile"), ["certbot"])
        self.assertIn("--dry-run", command)
        self.assertIn("secp384r1", command)
        self.assertNotIn("--new-key", command)

    def test_issue_reissues_when_profile_curve_changes_and_saves_no_secrets(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "certs"
            profile_dir = root / "acme" / "production-site-http01"
            root.mkdir(mode=0o700)
            (root / "acme").mkdir(mode=0o700)
            profile_dir.mkdir(mode=0o700)
            worker.write_new(profile_dir / "profile.json", json.dumps(worker.validate(self.issue_request())).encode())
            target = worker.validate(self.issue_request(certificate_key_type="ecdsa_p384"))
            with patch.object(worker.subprocess, "run", return_value=SimpleNamespace(returncode=0)) as run, \
                    patch.object(worker, "read_generated", side_effect=[b"-----BEGIN CERTIFICATE-----\nmock", b"-----BEGIN PRIVATE KEY-----\nmock"]):
                output = worker.issue(target, root, "/usr/bin/certbot")
            command = run.call_args.args[0]
            self.assertIn("--force-renewal", command)
            self.assertIn("--new-key", command)
            self.assertEqual(command[command.index("--elliptic-curve") + 1], "secp384r1")
            self.assertEqual(output["certificate_key_type"], "ecdsa_p384")
            saved = json.loads((profile_dir / "profile.json").read_text())
            self.assertEqual(saved["certificate_key_type"], "ecdsa_p384")
            self.assertNotIn("key_secret", saved)

    def test_issue_profile_migrates_from_p256_to_rsa_and_persists_algorithm(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "certs"
            profile_dir = root / "acme" / "production-site-http01"
            root.mkdir(mode=0o700)
            (root / "acme").mkdir(mode=0o700)
            profile_dir.mkdir(mode=0o700)
            worker.write_new(profile_dir / "profile.json", json.dumps(worker.validate(self.issue_request())).encode())
            target = worker.validate(self.issue_request(certificate_key_type="rsa_2048"))
            with patch.object(worker.subprocess, "run", return_value=SimpleNamespace(returncode=0)) as run, \
                    patch.object(worker, "read_generated", side_effect=[b"-----BEGIN CERTIFICATE-----\nmock", b"-----BEGIN PRIVATE KEY-----\nmock"]):
                output = worker.issue(target, root, "/usr/bin/certbot")
            command = run.call_args.args[0]
            self.assertIn("--force-renewal", command)
            self.assertIn("--new-key", command)
            self.assertEqual(command[command.index("--key-type") + 1], "rsa")
            self.assertEqual(command[command.index("--rsa-key-size") + 1], "2048")
            self.assertNotIn("--elliptic-curve", command)
            self.assertEqual(output["certificate_key_type"], "rsa_2048")
            self.assertEqual(json.loads((profile_dir / "profile.json").read_text())["certificate_key_type"], "rsa_2048")

    def test_failed_certbot_run_keeps_old_profile(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "certs"
            profile_dir = root / "acme" / "production-site-http01"
            root.mkdir(mode=0o700)
            (root / "acme").mkdir(mode=0o700)
            profile_dir.mkdir(mode=0o700)
            old = json.dumps(worker.validate(self.issue_request())).encode()
            worker.write_new(profile_dir / "profile.json", old)
            with patch.object(worker.subprocess, "run", return_value=SimpleNamespace(returncode=1)):
                with self.assertRaisesRegex(worker.AcmeError, "acme.certbot_failed"):
                    worker.issue(self.issue_request(certificate_key_type="ecdsa_p384"), root, "/usr/bin/certbot")
            self.assertEqual((profile_dir / "profile.json").read_bytes(), old)


if __name__ == "__main__":
    unittest.main()
