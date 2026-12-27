"""Replay WordPress REST requests through the isolated Wormation worker."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import sys
import time
import editorial
from urllib.parse import urlsplit, parse_qs
from uuid import UUID

STANDARD_ORIGIN = "https://blog.example.org"
ORIGIN = STANDARD_ORIGIN + ":9443"
SECRET = "wp-fixture-sentinel"
BASIC = "Basic " + base64.b64encode(("author:" + SECRET).encode()).decode()
PICKERS = dict(postId="posts", pageId="pages", authorId="users", userId="users",
               categoryId="categories", tagId="tags", mediaId="media", featuredMediaId="media")
ITEM = {"id": 7, "title": "Café", "terms": [1, 2]}
DOC = dict(title="{{ $json.title }}", content="<p>Ünicode</p>", slug="café")
USER = dict(username="reader", email="reader@example.org")
PAGE = dict(pagination="all", pageSize=1)
LISTS = {"legacy": "posts", "find": "posts", "findPages": "pages", "findUsers": "users",
         "findCategories": "categories", "findTags": "tags"}
POST = dict(id=7, link=ORIGIN + "/article", title="A title", content="Text")
TERM = dict(id=7, name="A & B", slug="café")
POSTS = dict(resource="posts", operation="find")
DIRECT = dict(keepOnlySet=True, assignments=[dict(name="postId", value="{{ $json.id }}")])
GROUPED = dict(keepOnlySet=True, assignments=[
    dict(name="postId", value="{{ $json.posts[0].id }}"),
    dict(name="next", value="{{ $json.nextPage }}")])
CASES = [
    ("legacy", dict(search="a + b", page="2"), "Basic", 1),
    ("get", dict(postId="{{ $json.id }}"), "Basic", 1),
    ("find", PAGE, "Bearer", 100),
    ("createPost", dict(DOC, categoryIds="{{ $json.terms }}", tagIds="[3]"), "Basic", 1),
    ("updatePost", dict(postId="7", status="publish"), "Basic", 1),
    ("findPages", PAGE, "Basic", 2),
    ("getPage", dict(pageId="7"), "Bearer", 1),
    ("createPage", DOC, "Bearer", 1),
    ("updatePage", dict(pageId="7", title="Update"), "Basic", 1),
    ("findUsers", PAGE, "Basic", 2),
    ("getUser", dict(userId="7"), "Basic", 1),
    ("createUser", USER, "Basic", 1),
    ("updateUser", dict(userId="7", role="editor", firstName="Jane"), "Bearer", 1),
    ("findCategories", dict(search="café"), "Basic", 1),
    ("findTags", {}, "Bearer", 1),
    ("forbidden", dict(operation="updatePost", postId="7", status="publish"), "Bearer", 1),
    ("bad-total", dict(PAGE, operation="findPages"), "Basic", 1),
    ("too-many", dict(PAGE, operation="find"), "Basic", 1),
    ("lost", dict(DOC, operation="createPost"), "Basic", 1),
    ("echo", dict(USER, operation="createUser"), "Basic", 1),
]


def run_draft(call, flow, expected):
    run = call("RunService/StartRun", flowId=flow["id"], draft=flow, inputJson="[{}]")["runId"]
    call("RunService/WatchRun", runId=run)
    state = call("RunService/GetRun", runId=run)["state"]
    assert state["run"]["status"] == "succeeded", state
    nodes = {n["nodeId"]: n for n in state["nodes"]}
    assert int(nodes["read"].get("itemCounts", {}).get("main", 0)) == len(expected), nodes
    if not expected:
        assert nodes.get("out", {}).get("status", "skipped") == "skipped", nodes
        return
    result = call("RunService/GetNodeData", runId=run, nodeId="out", side="DATA_SIDE_OUTPUT")
    assert json.loads(result["itemsJson"]) == expected, result


def read_all(call):
    # GetNodeData defaults to 50 items. Read the entire 100-page fixture.
    def request(method, **params):
        if method == "RunService/GetNodeData":
            params["limit"] = 500
        return call(method, **params)
    return request


def save_draft(call, flow_id, kind, config, mapping):
    flow = call("FlowService/GetFlow", id=flow_id)["flow"]
    start, = [node for node in flow["nodes"] if node["type"] == "trigger.start"]
    flow.update(nodes=[start, dict(id="read", type=kind, configJson=json.dumps(config)),
                       dict(id="out", type="core.set", configJson=json.dumps(mapping))],
                edges=[{"from": start["id"], "to": "read"}, {"from": "read", "to": "out"}])
    saved = call("FlowService/SaveFlow", flow=flow, expectedDraftVersion=flow["draftVersion"])["flow"]
    reopened = call("FlowService/GetFlow", id=flow_id)["flow"]
    assert reopened["draftVersion"] == saved["draftVersion"]
    read, = [node for node in reopened["nodes"] if node["id"] == "read"]
    assert read["type"] == kind and json.loads(read["configJson"]) == config
    return reopened


def install(api, call, bundle, marketplace=False):
    p = api.install(call, bundle, "wormation/plugin-wordpress" if marketplace else None)
    packed = json.loads(bundle.read_bytes())
    manifest = packed["manifest"]
    assert manifest["hosts_from_credentials"] and manifest["tenant_hosts"]
    assert {c["id"]: c["test_path"] for c in manifest["credential_types"]} == {
        "basic": "/wp-json/wp/v2/users/me", "bearer": "/wp-json/wp/v2/users/me"}
    assert manifest["icon"] == "plugin:wordpress"
    assert manifest["icons"]["wordpress"].startswith("<svg")
    version = manifest["version"]
    component = base64.b64decode(packed["component"])
    assert component == Path("plugin.wasm").read_bytes()
    digest = hashlib.sha256(component).hexdigest()
    kinds = {name: f"tenantpkg.wordpress.wordpress.{name}@{version}:{digest}" for name in ("content", "upload")}
    assert set(p["kinds"]) == set(kinds.values())
    recipes = {r["strategy"]: r["id"] for r in p["credentialRequests"]}
    activation = dict(package="wordpress", version=version, enabled=True,
                      hosts=[], approvedTypes=list(recipes.values()),
                      installation=p["installation"], acknowledgeUnsigned=True)
    grants = {(op["kind"], op["operation"]) for op in p["operations"]}
    assert grants == ({(kinds["content"], "choices:" + key) for key in PICKERS}
                      | {(kinds["upload"], op) for op in ("binary-upload", "binary-upload-form-data")})
    def activate(exclude=""):
        call("PluginService/SetPluginActivation", **activation, operations=[
            dict(op, approved=True) for op in p["operations"] if op["operation"] != exclude])
    activate()
    installed = next(item for item in call("PluginService/ListPlugins")["plugins"]
                     if item["installation"] == p["installation"])
    nodes = {item["type"]: item for item in call("FlowService/ListNodeTypes")["types"]}
    assert all(nodes[name]["customIcon"] == installed["customIcon"] for name in kinds.values())
    return kinds, recipes, activation, activate


def check_credential_host(api, call, kinds, recipes, calls):
    """A fresh connection must work before any host has been approved."""
    create = "CredentialService/CreateCredential"
    try:
        call(create, name="Unapproved port", type=recipes["Bearer"],
             fields=dict(origin=ORIGIN, token=SECRET))
    except RuntimeError as err:
        assert "approved host" in str(err) and SECRET not in str(err)
    else:
        raise AssertionError("A non-default port needs explicit approval")
    credential = call(create, name="Standard HTTPS", type=recipes["Basic"],
                      fields=dict(origin=STANDARD_ORIGIN + "/blog", user="author", password=SECRET))["credential"]["id"]
    read = kinds["content"]
    assert api.run(call, read, dict(credential=credential, siteOrigin="https://other.example.org"),
                   [{}])["status"] == "failed"
    assert not calls
    result = api.run(call, read, dict(credential=credential, operation="find"), [{}])
    assert result["status"] == "succeeded", result.get("error")
    flow = call("FlowService/CreateFlow", name="Credential host")["flow"]["id"]
    choices = call("PluginService/LookupPluginChoices", kind=read, credentialId=credential,
                   flowId=flow, field="postId", parents={"lookupStatus": "publish"})
    assert choices["choices"][0]["value"] == "1"
    editorial.respond.payload = bytes(range(256))
    editorial.respond.mode = "ok"
    assert editorial.illustration(call, kinds, credential)["upload"]["status"] == "succeeded"
    assert [(method, urlsplit(path).path) for method, path, _ in calls] == [
        ("GET", editorial.PREFIX + "posts"), ("GET", editorial.PREFIX + "posts"),
        ("POST", editorial.PREFIX + "media")]
    calls.clear()
    print("Empty host list: find, lookup, upload and unapproved port denial passed", flush=True)


def check(api, args):
    calls = []
    passwords = set()
    mode, auth = "legacy", ""

    def respond(method, path, headers, raw):
        if mode in ("editorial", "credential-host") and path == "/source":
            assert method == "GET" and "Authorization" not in headers
            return 200, editorial.respond.payload
        assert headers["x-fixture-origin"] == (STANDARD_ORIGIN if mode == "credential-host" else ORIGIN)
        assert headers.get("Authorization") == {"": None, "Basic": BASIC, "Bearer": "Bearer " + SECRET}[auth]
        if mode in ("editorial", "credential-host"):
            return editorial.respond(method, path, headers, raw, calls)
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
        if mode in ("timeout", "write-timeout"):
            time.sleep(32)
        if mode == "lost":
            return None, {}
        if mode == "forbidden":
            return 403, {"message": SECRET}
        if mode == "blocked-pages":
            return 403, b"<html>private-detail</html>", {"Content-Type": "text/html; charset=UTF-8"}
        row = dict(id=7, link=ORIGIN + "/article", name="A &amp; B", slug="café",
                   title={"rendered": "A <b>title</b>"}, content={"rendered": "<script>drop</script>Text"})
        if url.path.endswith("/users"):
            row["password"] = "never-output"
        if method == "POST":
            if mode in ("createUser", "echo"):
                assert password and body["roles"] == ["subscriber"]
            if mode == "echo":
                row["slug"] = password
            row["status"] = body.get("status", "draft")
            return 201, row
        if "page" not in params:
            return 200, row
        page = int(params["page"][0])
        if mode == "draft":
            if params.get("search") == ["none"]:
                return 200, [], {"X-WP-TotalPages": "0"}
            return 200, [dict(row, id=6+page)], {"X-WP-TotalPages": "2"}
        if mode == "origins":
            index = int(params["search"][0])
            if index == 2:
                return 403, {"message": SECRET}
            values = {1: [row, row], 15: [dict(row, id=15)]}.get(index, [])
            return 200, values, {"X-WP-TotalPages": str(int(bool(values)))}
        if mode in ("changed", "mixed"):
            values = [row, None] if mode == "mixed" and page == 2 else [row]
            return 200, values, {"X-WP-TotalPages": str(page+1 if mode == "changed" else 2)}
        pages = {"find": 100, "too-many": 101, "bad-total": "invalid"}.get(mode, 2)
        return 200, [row], {"X-WP-TotalPages": str(pages)}

    with api.tenant(respond) as call:
        if args.previous:
            assert hashlib.sha256(args.previous.read_bytes()).hexdigest() == (
                "8a7ee6d0c219d1bd616bbb3ed28bb6ae5c106eb0b602f4662c479bdbbd7f53e7")
            old_plugin = api.install(call, args.previous)
            old_kind, = old_plugin["kinds"]
            old_recipes = {r["strategy"]: r["id"] for r in old_plugin["credentialRequests"]}
            call("PluginService/SetPluginActivation", package="wordpress", version="0.2.0",
                  installation=old_plugin["installation"], enabled=True, acknowledgeUnsigned=True,
                 hosts=[urlsplit(ORIGIN).netloc], approvedTypes=list(old_recipes.values()))
            old_id = call("FlowService/CreateFlow", name="WordPress upgrade")["flow"]["id"]
            original = save_draft(call, old_id, old_kind, dict(operation="find",siteOrigin=ORIGIN,groupedPage=True), GROUPED)
            call("VersionService/PublishFlow", flowId=old_id, expectedDraftVersion=original["draftVersion"],
                 expectedPublishedVersion=original.get("publishedVersion", "0"))
            mode = "draft"
            run_draft(call, original, [{"postId": 7, "next": 2}])
            assert len(calls) == 1
            calls.clear()
        kinds, recipes, activation, activate = install(api, call, args.bundle, args.marketplace)
        mode, auth = "credential-host", "Basic"
        check_credential_host(api, call, kinds, recipes, calls)
        activation["hosts"] = [urlsplit(ORIGIN).netloc]
        activate()
        kind = kinds["content"]
        def create(name, recipe, fields):
            return call("CredentialService/CreateCredential", name=name, type=recipe, fields=fields)["credential"]["id"]

        smoke_account = "WordPress smoke account"
        accounts = {}
        for strategy in recipes:
            new = dict(origin=ORIGIN, user="author", password=SECRET) if strategy == "Basic" else dict(origin=ORIGIN, token=SECRET)
            label = smoke_account if strategy == "Basic" else "New bearer"
            accounts[strategy] = [(old_kind, create("Old "+strategy, old_recipes[strategy], new)),
                                  (kind, create(label, recipes[strategy], new))]
        posts = dict(POSTS, credential=accounts["Basic"][1][1])
        smoke = {"format": 1, "variables": {}, "flows": [{
            "key": "de03fd51-24ae-4aeb-a682-40539c14d530", "name": "WordPress · list posts",
            "credentials": [dict(type=recipes["Basic"], name=smoke_account)], "settings": {"tags": ["node-smoke-test"]},
            "definition": {"edges": [{"from": "start", "to": "read"}], "nodes": [
                {"id": "start", "type": "trigger.start", "position": {"x": 0, "y": 0}, "config": {}},
                {"id": "read", "type": kind, "position": {"x": 270, "y": 0},
                 "config": dict(POSTS, credential="rustmation:credential:0")},
            ]}}]}
        definition = smoke["flows"][0]["definition"]
        definition["edges"].append({"from": "read", "to": "out"})
        definition["nodes"].append(dict(id="out", type="core.set", position=dict(x=540, y=0), config=DIRECT))
        if not args.export_smoke:
            assert json.loads(Path("smoke.json").read_text()) == smoke
        flow_id, = call("VersionService/ImportBundle", bundleJson=json.dumps(smoke))["flowIds"]
        def verify_drafts():
            nonlocal mode, auth
            mode, auth = "draft", "Basic"
            run_draft(call, call("FlowService/GetFlow", id=flow_id)["flow"], [{"postId": 7}])
            assert len(calls) == 1
            for fields, mapping, expected, count in [
                (dict(PAGE, groupedPage=False), DIRECT, [{"postId": 7}, {"postId": 8}], 2),
                (dict(groupedPage=True), GROUPED, [{"postId": 7, "next": 2}], 1),
                (dict(search="none"), DIRECT, [], 1),
            ]:
                calls.clear()
                draft = save_draft(call, flow_id, kind, dict(posts, **fields), mapping)
                run_draft(call, draft, expected)
                assert len(calls) == count
            calls.clear()
            api.check_second_version(call, args.bundle, activation, flow_id)
            print("Smoke, saved direct/grouped drafts, empty downstream and pin retention passed", flush=True)
            if args.previous:
                assert call("FlowService/GetFlow", id=old_id)["flow"]["nodes"] == original["nodes"]
                upgraded = save_draft(call, old_id, kind, dict(posts, groupedPage=True), GROUPED)
                assert upgraded["publishedVersion"] == original["draftVersion"]
                run_draft(call, upgraded, [{"postId": 7, "next": 2}])
                restored = call("VersionService/RestoreVersion", flowId=old_id, version=original["draftVersion"],
                                expectedDraftVersion=upgraded["draftVersion"])["flow"]
                assert restored["nodes"] == original["nodes"] and len(calls) == 1
                auth = ""
                run_draft(call, restored, [{"postId": 7, "next": 2}])
                assert len(calls) == 2 and all(method == "GET" for method, _, _ in calls)
                print("Published 0.2.0 pin, grouped upgrade and rollback passed", flush=True)
        verify_drafts()

        print(kind, recipes, hashlib.sha256(args.bundle.read_bytes()).hexdigest(), flush=True)
        cases = CASES + ([
            ("timeout", dict(operation="get", postId="7"), "Basic", 1),
            ("write-timeout", dict(operation="createPost", title="Timeout"), "Basic", 1),
        ] if args.timeout else [])
        for mode, fields, auth, count in cases:
            config = fields.copy()
            if mode != "legacy":
                config.setdefault("operation", mode)
            ok = mode not in ("forbidden", "bad-total", "too-many", "lost", "echo", "timeout", "write-timeout")
            observed = []
            for node, credential in accounts[auth]:
                if mode == "write-timeout" and node == old_kind:
                    continue
                calls.clear()
                before = time.monotonic()
                settings = dict(config, credential=credential)
                if node == old_kind:
                    settings["siteOrigin"] = ORIGIN
                if mode in LISTS:
                    settings["groupedPage"] = True
                if node == kind:
                    op = config.get("operation", "find")
                    resource = "pages" if op.endswith("Page") else "users" if op.endswith("User") else "posts"
                    settings["resource"] = LISTS.get(op, resource)
                result = api.run(call, node, settings, [ITEM])
                if mode == "timeout":
                    assert 29 <= time.monotonic()-before < 36
                if mode == "write-timeout":
                    assert "may have succeeded" in result["error"], result["error"]
                assert all(s not in json.dumps(result) for s in [SECRET, BASIC, "never-output", *passwords])
                assert len(calls) == count and result["status"] == ("succeeded" if ok else "failed"), (
                    mode, node, len(calls), result.get("error"))
                observed.append((calls.copy(), json.loads(result.get("itemsJson") or "[]")))
            if mode != "write-timeout":
                assert observed[0] == observed[1], mode
            if mode == "createPost":
                assert observed[1][1] == [dict(id=7, link=POST["link"], slug="café", status="draft")]
            if mode in LISTS:
                calls.clear()
                direct = dict(config, resource=LISTS[mode], credential=accounts[auth][1][1])
                result = api.run(read_all(call), kind, direct, [ITEM])
                resource = LISTS[mode]
                projected = {"users": dict(TERM, link=POST["link"]), "tags": TERM, "categories": TERM}
                assert result["status"] == "succeeded" and calls == observed[0][0]
                assert int(result["total"]) == count
                assert json.loads(result["itemsJson"]) == [projected.get(resource, POST)] * count, mode
            print(mode, count, "requests per implementation", flush=True)
        def verify_origins():
            nonlocal auth, mode
            auth = "Basic"
            for mode in ("changed", "mixed"):
                for grouped in (False, True):
                    calls.clear()
                    result = api.run(call, kind, dict(posts, pagination="all", groupedPage=grouped),
                                     [ITEM], collect=True)
                    assert len(calls) == 2 and json.loads(result["itemsJson"]) == []
                    error, = result["failures"]
                    assert "item 0:" in error["error"], error
            mode = "origins"
            inputs = [dict(index=str(i)) for i in range(16)]
            for collect in (True, False):
                calls.clear()
                result = api.run(call, kind, dict(posts, search="{{ $json.index }}"), inputs, collect=collect)
                assert [parse_qs(urlsplit(path).query)["search"][0] for _, path, _ in calls] == [
                    str(i) for i in range(16 if collect else 3)]
                assert SECRET not in json.dumps(result)
                if collect:
                    assert json.loads(result["itemsJson"]) == [POST, POST, dict(POST, id=15)]
                    error, = result["failures"]
                    assert "item 2:" in error["error"], error
                else:
                    assert result["status"] == "failed"
            print("Atomic pages, empty first input, duplicates, index 15, collect and stop passed", flush=True)
        verify_origins()
        calls.clear()
        mode, auth = "blocked-pages", "Basic"
        result = api.run(call, kind, dict(resource="pages", operation="findPages",
                                         credential=accounts[auth][1][1]), [ITEM])
        assert result["status"] == "failed" and len(calls) == 1
        assert "HTML access denial" in result["error"] and "HTTP 403" in result["error"]
        assert "private-detail" not in json.dumps(result)
        calls.clear()
        mode, auth = "subdir", "Bearer"
        sub = create("Subdirectory", recipes[auth], dict(origin=ORIGIN+"/blog", token=SECRET))
        result = api.run(call, kind, dict(credential=sub), [ITEM])
        assert result["status"] == "succeeded" and len(calls) == 1, result.get("error")
        calls.clear()
        invalid = [(dict(credential=sub, siteOrigin=ORIGIN), 1), (dict(PAGE, credential=sub), 11),
                   (dict(DOC, operation="createPost"), 1), (dict(siteOrigin=ORIGIN), 1),
                   (dict(groupedPage="false", credential=sub), 1), (dict(posts, resource="users"), 1)]
        for fields, n in invalid:
            try:
                result = api.run(call, kind, fields, [ITEM]*n)
            except RuntimeError as err:
                assert "credential" in str(err).lower() or "valid operation" in str(err), err
            else:
                assert result["status"] == "failed"
            assert not calls
        mode, auth = "batch", "Basic"
        before = len(passwords)
        result = api.run(call, kind, dict(resource="users", operation="createUser", credential=accounts[auth][1][1],
                                          username="{{ $json.user }}", email="{{ $json.email }}"),
                         [dict(user=f"user{i}", email=f"user{i}@example.org") for i in range(16)])
        assert result["status"] == "succeeded" and len(passwords)-before == 16
        assert [body["username"] for _, _, body in calls] == [f"user{i}" for i in range(16)]
        assert all(secret not in json.dumps(result) for secret in passwords)
        calls.clear()
        try:
            save_draft(call, flow_id, kind, dict(posts, resource="users"), DIRECT)
        except RuntimeError as err:
            assert "valid operation" in str(err)
        else:
            raise AssertionError("Mismatched operation saved")
        blocked = create("Private", recipes["Bearer"], dict(origin="https://192.168.10.20/blog", token=SECRET))
        private = api.run(call, kind, dict(credential=blocked), [ITEM])
        assert private["status"] == "failed" and not calls
        mode, auth = "editorial", "Bearer"
        editorial.verify(api, call, kinds, sub, blocked, activate, PICKERS, calls, args.timeout)
        other = call("TeamService/CreateTenant", name="Second", slug="second")["tenantId"]
        call("TeamService/SwitchTenant", tenantId=other)
        assert not call("PluginService/ListPlugins").get("plugins")
        try:
            api.run(call, kind, posts, [ITEM])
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
    parser.add_argument("--previous", type=Path, default=Path("target/wordpress-0.2.0.wormation-plugin"),
                        help="published 0.2.0 bundle for comparison and rollback")
    parser.add_argument("--export-smoke", type=Path)
    for flag in ["marketplace", "timeout"]:
        parser.add_argument("--"+flag, action="store_true")
    args = parser.parse_args()
    sys.path.insert(0, str(args.wormation.resolve() / "crates/plugin-host/fixtures"))
    import integration
    if "WORMATION_SERVER" in os.environ:
        integration.SERVER = Path(os.environ["WORMATION_SERVER"]).resolve()
    check(integration, args)
