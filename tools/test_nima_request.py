"""Pure tests of the two explicit packaging request input routes."""
import unittest
from nima_pack import request

HEAD = "a" * 40
RUN = "1234"
MANUAL = dict(GITHUB_REPOSITORY="obra/photo-management", GITHUB_SHA=HEAD,
              GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REF="refs/heads/main")
CREATED = dict(GITHUB_REPOSITORY="obra/photo-management", GITHUB_SHA=HEAD,
               GITHUB_EVENT_NAME="create", GITHUB_REF_TYPE="branch", GITHUB_ACTOR="obra",
               GITHUB_TRIGGERING_ACTOR="obra", GITHUB_REF=f"refs/heads/dot/nima-embed-{HEAD}-{RUN}")


class RequestTests(unittest.TestCase):
    def test_existing_main_dispatch_and_owner_exact_create(self):
        self.assertEqual(request.resolve_run_id(MANUAL, RUN), RUN)
        self.assertEqual(request.resolve_run_id(CREATED, ""), RUN)

    def test_reject_other_branches_repos_actors_events_and_malformed_ids(self):
        for key, bad in (
            ("GITHUB_SHA", "b" * 40),
            ("GITHUB_REF", f"refs/heads/dot/nima-qualify-{HEAD}"),
            ("GITHUB_REF", f"refs/heads/dot/nima-embed-{HEAD}-01"),
            ("GITHUB_REF", f"refs/heads/dot/nima-embed-{HEAD}-0"),
            ("GITHUB_REF", f"refs/heads/dot/nima-embed-{HEAD}-1234/extra"),
            ("GITHUB_REF", f"refs/heads/dot/nima-embed-{HEAD}-1234\nextra"),
            ("GITHUB_REF", f"refs/tags/dot/nima-embed-{HEAD}-{RUN}"),
            ("GITHUB_REF_TYPE", "tag"),
            ("GITHUB_REPOSITORY", "fork/photo-management"),
            ("GITHUB_ACTOR", "other"),
            ("GITHUB_TRIGGERING_ACTOR", "other"),
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_EVENT_NAME", "pull_request_target"),
        ):
            with self.subTest(key=key, bad=bad), self.assertRaises(ValueError):
                request.resolve_run_id({**CREATED, key: bad}, "")
        for bad in ("", "0", "-1", "+1", "01", "123abc", "\n123", "1234\n", "1" * 21):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                request.resolve_run_id(MANUAL, bad)
        with self.assertRaises(ValueError):
            request.resolve_run_id({**MANUAL, "GITHUB_REF": "refs/heads/other"}, RUN)
        with self.assertRaises(ValueError):
            request.resolve_run_id(CREATED, "9876")
