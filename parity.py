"""Replay WordPress REST requests through the isolated Wormation worker."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import sys
import time
from urllib.parse import urlsplit, parse_qs
from uuid import UUID

ORIGIN = "https://blog.example.org:9443"
SECRET = "wp-fixture-sentinel"
BASIC = "Basic " + base64.b64encode(("author:" + SECRET).encode()).decode()
NATIVE = "integration.wordpress"
ITEM = {"id": 7, "title": "Café", "terms": [1, 2]}
DOC = dict(title="{{ $json.title }}", content="<p>Ünicode</p>", slug="café")
USER = dict(username="reader", email="reader@example.org")
PAGE = dict(pagination="all", pageSize=1)
CASES = [
    ("legacy", dict(search="a + b", page="2"), "", 1),
    ("get", dict(postId="{{ $json.id }}"), "", 1),
    ("find", PAGE, "Bearer", 100),
    ("createPost", dict(DOC, categoryIds="{{ $json.terms }}", tagIds="[3]"), "Basic", 1),
    ("updatePost", dict(postId="7", status="publish"), "Basic", 1),
    ("findPages", PAGE, "", 2),
    ("getPage", dict(pageId="7"), "Bearer", 1),
    ("createPage", DOC, "Bearer", 1),
    ("updatePage", dict(pageId="7", title="Update"), "Basic", 1),
    ("findUsers", PAGE, "Basic", 2),
    ("getUser", dict(userId="7"), "Basic", 1),
    ("createUser", USER, "Basic", 1),
    ("updateUser", dict(userId="7", role="editor", firstName="Jane"), "Bearer", 1),
    ("findCategories", dict(search="café"), "", 1),
    ("findTags", {}, "Bearer", 1),
    ("forbidden", dict(operation="updatePost", postId="7", status="publish"), "Bearer", 1),
    ("bad-total", dict(PAGE, operation="findPages"), "", 1),
    ("too-many", dict(PAGE, operation="find"), "", 1),
    ("lost", dict(DOC, operation="createPost"), "Basic", 1),
    ("echo", dict(USER, operation="createUser"), "Basic", 1),
]


def check(api, args):
    calls = []
    passwords = set()
    mode, auth = "legacy", ""

    def respond(method, path, headers, raw):
        assert headers["x-fixture-origin"] == ORIGIN
        assert headers.get("Authorization") == {"": None, "Basic": BASIC, "Bearer": "Bearer " + SECRET}[auth]
        url = urlsplit(path)
        params = parse_qs(url.query)
        assert url.path.startswith(("/blog" if mode == "subdir" else "") + "/wp-json/wp/v2/")
        body = json.loads(raw) if raw else {}
        password = body.pop("password", None)
        if password:
            assert len(password) == 64 and password not in passwords
            assert UUID(password[:32]).version == UUID(password[32:]).version == 4
            passwords.add(password)
        calls.append((method, path, body))
        if mode == "timeout":
            time.sleep(32)
        if mode == "lost":
            return None, {}
        if mode == "forbidden":
            return 403, {"message": SECRET}
        row = dict(id=7, link=ORIGIN + "/article", name="A &amp; B", slug="café",
                   title={"rendered": "A <b>title</b>"}, content={"rendered": "<script>drop</script>Text"})
        if method == "POST":
            if mode in ("createUser", "echo"):
                assert password and body["roles"] == ["subscriber"]
            if mode == "echo":
                row["slug"] = password
            row["status"] = body.get("status", "draft")
            return 201, row
        if "page" not in params:
            return 200, row
        pages = {"find": 100, "too-many": 101, "bad-total": "invalid"}.get(mode, 2)
        return 200, [row], {"X-WP-TotalPages": str(pages)}

    if args.migration:
        with api.tenant(respond) as call:
            assert api.native_resume(call, NATIVE, dict(siteOrigin=ORIGIN), [ITEM])[0]["nextPage"] == 2
    with api.tenant(respond) as call:
        p = api.install(call, args.bundle, "wormation/plugin-wordpress" if args.marketplace else None)
        kind, = p["kinds"]
        recipes = {r["strategy"]: r["id"] for r in p["credentialRequests"]}
        activation = dict(package="wordpress", version=p["version"], enabled=True,
                          hosts=[urlsplit(ORIGIN).netloc], approvedTypes=list(recipes.values()),
                          installation=p["installation"], acknowledgeUnsigned=True)
        call("PluginService/SetPluginActivation", **activation)
        smoke = {"format": 1, "variables": {}, "flows": [{
            "key": "de03fd51-24ae-4aeb-a682-40539c14d530", "name": "WordPress · public posts",
            "credentials": [], "settings": {"tags": ["node-smoke-test"]},
            "definition": {"edges": [{"from": "start", "to": "read"}], "nodes": [
                {"id": "start", "type": "trigger.start", "position": {"x": 0, "y": 0}, "config": {}},
                {"id": "read", "type": kind, "position": {"x": 270, "y": 0},
                 "config": {"operation": "find", "siteOrigin": "https://blog.example.org"}},
            ]}}]}
        if args.marketplace:
            assert json.loads(Path("smoke.json").read_text()) == smoke
        flow_id, = call("VersionService/ImportBundle", bundleJson=json.dumps(smoke))["flowIds"]

        def create(name, recipe, fields):
            return call("CredentialService/CreateCredential", name=name, type=recipe, fields=fields)["credential"]["id"]

        accounts = {"": [(NATIVE, ""), (kind, "")]}
        for strategy in recipes:
            old = dict(origin=ORIGIN, username="author", password=SECRET) if strategy == "Basic" else dict(origin=ORIGIN, token=SECRET)
            new = dict(origin=ORIGIN, user="author", password=SECRET) if strategy == "Basic" else old
            accounts[strategy] = [(NATIVE, create("Old "+strategy, "http"+strategy, old)),
                                  (kind, create("New "+strategy, recipes[strategy], new))]
        print(kind, recipes, hashlib.sha256(args.bundle.read_bytes()).hexdigest(), flush=True)
        cases = CASES + ([("timeout", dict(operation="get", postId="7"), "", 1)] if args.timeout else [])
        for mode, fields, auth, count in cases:
            config = dict(siteOrigin=ORIGIN, **fields)
            if mode != "legacy":
                config.setdefault("operation", mode)
            ok = mode not in ("forbidden", "bad-total", "too-many", "lost", "echo", "timeout")
            observed = []
            for node, credential in accounts[auth]:
                calls.clear()
                before = time.monotonic()
                result = api.run(call, node, dict(config, credential=credential) if credential else config, [ITEM])
                if mode == "timeout":
                    assert 29 <= time.monotonic()-before < 36
                assert all(s not in json.dumps(result) for s in [SECRET, BASIC, *passwords])
                assert len(calls) == count and result["status"] == ("succeeded" if ok else "failed"), (
                    mode, node, len(calls), result.get("error"))
                observed.append((calls.copy(), json.loads(result.get("itemsJson") or "[]")))
            assert observed[0] == observed[1], mode
            print(mode, count, "requests per implementation", flush=True)
        calls.clear()
        mode, auth = "subdir", "Bearer"
        sub = create("Subdirectory", recipes[auth], dict(origin=ORIGIN+"/blog", token=SECRET))
        result = api.run(call, kind, dict(siteOrigin=ORIGIN+"/blog", credential=sub), [ITEM])
        assert result["status"] == "succeeded" and len(calls) == 1, result.get("error")
        calls.clear()
        for fields, n in [(dict(credential=sub), 1), (dict(PAGE, operation="find"), 11),
                          (dict(DOC, operation="createPost"), 1)]:
            result = api.run(call, kind, dict(siteOrigin=ORIGIN, **fields), [ITEM]*n)
            assert result["status"] == "failed" and not calls
        mode, auth = "batch", "Basic"
        before = len(passwords)
        result = api.run(call, kind, dict(siteOrigin=ORIGIN, operation="createUser", credential=accounts[auth][1][1],
                                          username="{{ $json.user }}", email="{{ $json.email }}"),
                         [dict(user=f"user{i}", email=f"user{i}@example.org") for i in range(16)])
        assert result["status"] == "succeeded" and len(passwords)-before == 16
        assert [body["username"] for _, _, body in calls] == [f"user{i}" for i in range(16)]
        assert all(secret not in json.dumps(result) for secret in passwords)
        calls.clear()
        if args.migration:
            for old, new, site in [("", "Basic", ORIGIN), ("Basic", "Bearer", ORIGIN),
                                   ("Bearer", "Basic", ORIGIN), ("", "", "http://blog.example.org:9443")]:
                flow = call("FlowService/CreateFlow", name="Unsupported WordPress binding")["flow"]
                start, = flow["nodes"]
                config = dict(siteOrigin=site, credential=accounts[old][0][1])
                flow.update(nodes=[start, dict(id="step", type=NATIVE, configJson=json.dumps(config))],
                            edges=[{"from": start["id"], "to": "step"}])
                saved = call("FlowService/SaveFlow", flow=flow, expectedDraftVersion=flow["draftVersion"])["flow"]
                preview = call("FlowService/ReviewPluginReplacement", flowId=saved["id"], nodeId="step",
                               draftVersion=saved["draftVersion"], credentialId=accounts[new][1][1])
                assert preview["blockers"] and not preview.get("review")
            for strategy, fields in [("", {}), ("Basic", dict(operation="updatePost", postId="7", status="publish")),
                                      ("Bearer", dict(search="legacy"))]:
                api.migration(call, accounts[strategy], dict(siteOrigin=ORIGIN, **fields), activation)
                assert not calls
            api.check_second_version(call, args.bundle, activation, flow_id)
        other = call("TeamService/CreateTenant", name="Second", slug="second")["tenantId"]
        call("TeamService/SwitchTenant", tenantId=other)
        assert not call("PluginService/ListPlugins").get("plugins")
        try:
            api.run(call, kind, dict(siteOrigin=ORIGIN), [ITEM])
        except RuntimeError as err:
            assert SECRET not in str(err)
        else:
            raise AssertionError("foreign WordPress kind unexpectedly admitted")
        assert not calls
        if args.export_smoke:
            args.export_smoke.write_text(json.dumps(smoke, ensure_ascii=False, indent=2)+"\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wormation", type=Path, default=Path("../../wormation"))
    parser.add_argument("--bundle", type=Path, default=Path("target/wp.wormation-plugin"))
    parser.add_argument("--export-smoke", type=Path)
    for flag in ["migration", "marketplace", "timeout"]:
        parser.add_argument("--"+flag, action="store_true")
    args = parser.parse_args()
    sys.path.insert(0, str(args.wormation.resolve() / "crates/plugin-host/fixtures"))
    import integration
    check(integration, args)
