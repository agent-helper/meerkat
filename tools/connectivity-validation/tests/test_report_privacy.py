import argparse
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from report_privacy import public_report


class ReportPrivacyTests(unittest.TestCase):
    def test_observations_share_only_report_local_labels(self):
        network = argparse.Namespace(ssh_host="user@lab.invalid", mac_ip="10.9.8.7", linux_ip="10.9.8.6")
        source = {"paired": {"endpointID": "endpoint-raw", "deviceID": "device-raw"},
                  "admitted": {"endpoint_id": "endpoint-raw"},
                  "temporaryEndpointIDs": ["endpoint-raw", "second-raw"],
                  "detail": "device-raw via https://10.9.8.7:443 on user@lab.invalid (lab.invalid)"}
        report = public_report(source, network)
        self.assertEqual(report["admitted"]["endpoint_id"], report["paired"]["endpointID"])
        self.assertEqual(len(set(report["temporaryEndpointIDs"])), 2)
        for private in ("endpoint-raw", "device-raw", "second-raw", "10.9.8.7", "lab.invalid"):
            self.assertNotIn(private, json.dumps(report))
        self.assertEqual(source["paired"]["deviceID"], "device-raw")
