"""Installed WordPress fixtures. All network traffic goes through the test worker."""
import json
import time
import urllib.request
from urllib.parse import parse_qs, urlsplit


FIELDS = "id,title,alt_text,mime_type,source_url"
MEDIA = dict(id=19, title=dict(rendered="A <b>cover</b>"), alt_text="Sky",
             mime_type="image/png", source_url="https://cdn.example/cover.png")
PROJECTED = dict(MEDIA, title="A cover")
PREFIX = "/blog/wp-json/wp/v2/"


def illustration(call, kinds, credential, *, draft=False):
    """Run a real binary producer and optionally chain both WordPress writes."""
    flow = call("FlowService/CreateFlow", name="Illustration")["flow"]
    start, = flow["nodes"]
    edges = []

    def add(name, kind, **config):
        edges.append({"from": flow["nodes"][-1]["id"], "to": name})
        flow["nodes"].append(dict(id=name, type=kind, configJson=json.dumps(config)))

    add("file", "core.http", url="https://example.com/source", responseFormat="binary")
    add("upload", kinds["upload"], credential=credential, filename="cover.png", contentType="image/png")
    if draft:
        add("update", kinds["content"], credential=credential, resource="media",
            operation="updateMedia", mediaId="{{ $json.id }}", title="A cover", altText="Sky", caption="Blue")
        add("draft", kinds["content"], credential=credential, resource="posts",
            operation="createPost", title="Illustrated draft", categoryMode="single", categoryId="1",
            authorId="1", featuredMediaId="{{ $json.id }}")
    flow["edges"] = edges
    run = call("RunService/StartRun", flowId=flow["id"], draft=flow, inputJson="[{}]")["runId"]
    call("RunService/WatchRun", runId=run)
    return {n["id"]: call("RunService/GetNodeData", runId=run, nodeId=n["id"], side="DATA_SIDE_OUTPUT")
            for n in flow["nodes"] if n != start}


def check_multipart(headers, raw, payload):
    prefix = "multipart/form-data; boundary="
    assert headers["Content-Type"].startswith(prefix)
    boundary = headers["Content-Type"][len(prefix):].encode()
    header = (b'Content-Disposition: form-data; name="file"; filename="cover.png"\r\n'
              b'Content-Type: image/png\r\n\r\n')
    assert raw == b"--" + boundary + b"\r\n" + header + payload + b"\r\n--" + boundary + b"--\r\n"


def mcp(call, token, arguments):
    body = dict(jsonrpc="2.0", id=1, method="tools/call",
                params=dict(name="lookup_plugin_choices", arguments=arguments))
    req = urllib.request.Request(call.url + "/mcp", json.dumps(body).encode(), {
        "Authorization": "Bearer " + token, "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2025-06-18"})
    with urllib.request.urlopen(req, timeout=15) as response:
        data = response.read().decode()
    if not data.startswith("{"):
        data = next(line[5:] for line in data.splitlines() if line.startswith("data:") and "result" in line)
    return json.loads(data)


def verify(api, call, kinds, credential, blocked, activate, pickers, calls, timeout):
    kind = kinds["content"]
    flow = call("FlowService/CreateFlow", name="Lookup")["flow"]["id"]
    token = call("AuthService/IssueApiToken", name="Picker", scopes=["flows:write", "credentials:read"])["token"]
    limited = call("AuthService/IssueApiToken", name="No credential access", scopes=["flows:write"])["token"]
    lookup = "PluginService/LookupPluginChoices"
    base = dict(kind=kind, flowId=flow, credentialId=credential)
    search = "Café & sky"
    calls.clear()
    try:
        call(lookup, **dict(base, credentialId=blocked), field="mediaId")
    except RuntimeError:
        assert not calls
    else:
        raise AssertionError("Private destination reached by picker")
    for field, collection in pickers.items():
        parents = {"lookupStatus": "draft"} if collection in ("posts", "pages") else {}
        args = dict(kind=kind, flow_id=flow, credential_id=credential,
                    field=field, search=search, parents=parents)
        if field == "postId":
            assert "structuredContent" not in mcp(call, limited, args).get("result", {})
            assert not calls
        data = mcp(call, token, args)["result"]["structuredContent"]
        rows = data["choices"]
        assert len(rows) == 25 and rows[0]["label"] == rows[1]["label"] == "Duplicate"
        assert rows[0]["value"] == "1" and rows[1]["value"] == "2" and rows[2]["label"] == "slug-3"
        method, path, _ = calls.pop()
        assert not calls and method == "GET" and urlsplit(path).path == PREFIX + collection
        title = "title" if collection in ("posts", "pages", "media") else "name"
        expected = dict(search=[search], page=["1"], per_page=["25"], _fields=[f"id,{title},slug"])
        if parents:
            expected["status"] = ["draft"]
        if field == "featuredMediaId":
            expected["media_type"] = ["image"]
        assert parse_qs(urlsplit(path).query) == expected
        if field == "postId":
            # Continuations belong to the same caller and API token.
            failed = mcp(call, token, dict(args, continuation=data["continuation"]))
            assert "error" in failed or failed["result"].get("isError")
            assert len(calls) == 1 and parse_qs(urlsplit(calls.pop()[1]).query)["page"] == ["2"]
    activate("choices:postId")
    try:
        call(lookup, **base, field="postId", parents={"lookupStatus": "publish"})
    except RuntimeError as err:
        assert "approval" in str(err) and not calls
    else:
        raise AssertionError("Revoked search dispatched")
    activate()
    print("Eight MCP projections, scoped access, exact final page and grant revocation passed", flush=True)

    def run(operation, resource="media", *, success=True, **fields):
        calls.clear()
        config = dict(credential=credential, resource=resource, operation=operation, **fields)
        result = api.run(call, kind, config, [dict(id=19)])
        assert result["status"] == ("succeeded" if success else "failed"), result.get("error")
        if not success:
            assert not calls
            return
        assert len(calls) == 1
        return json.loads(result["itemsJson"])

    assert run("findMedia", search="Sky") == [PROJECTED]
    assert run("findMedia", groupedPage=True, pagination="all") == [dict(media=[PROJECTED], nextPage=None)]
    assert run("getMedia", mediaId="{{ $json.id }}") == [PROJECTED]
    assert run("updateMedia", mediaId="19", title="A cover", altText="Sky", caption="Blue") == [PROJECTED]
    assert calls[0][2] == dict(title="A cover", alt_text="Sky", caption="Blue")
    run("updateMedia", mediaId="19", altText=" ", success=False)
    run("updatePost", "posts", postId="7", categoryMode="single", categoryId="2", categoryIds="[99]",
        tagIds="[]", tagId="5", authorId="1", featuredMediaId="{{ $json.id }}")
    assert calls[0][2] == dict(categories=[2], tags=[], author=1, featured_media=19)
    run("updatePost", "posts", postId="7", categoryMode="single", categoryId="", tagIds=" ",
        authorId="", featuredMediaId="", title="Keep")
    assert calls[0][2] == dict(title="Keep")
    run("updatePage", "pages", pageId="7", authorId="2", featuredMediaId="19", tagIds="invalid")
    assert calls[0][2] == dict(author=2, featured_media=19)
    for invalid in [dict(authorId="0"), dict(categoryIds="[0]"), dict(tagIds=json.dumps([1]*101))]:
        run("updatePost", "posts", postId="7", title="Stop", success=False, **invalid)
    print("Media projections and exact assignment bodies passed", flush=True)

    upload = kinds["upload"]
    respond.payload = bytes(range(256))
    respond.mode = "ok"
    calls.clear()
    assert illustration(call, kinds, blocked)["upload"]["status"] == "failed" and not calls
    chain = illustration(call, kinds, credential, draft=True)
    assert all(step["status"] == "succeeded" for step in chain.values())
    assert [urlsplit(path).path for _, path, _ in calls] == [
        PREFIX + "media", PREFIX + "media/19", PREFIX + "posts"]
    assert calls[-1][2] == dict(title="Illustrated draft", status="draft", author=1,
                               categories=[1], featured_media=19)
    for mode, size, status, count in [
        ("ok", 5_000_000, "succeeded", 1), ("ok", 5_000_001, "failed", 0),
        ("denied", 256, "failed", 0), ("oversized", 256, "failed", 1),
        ("lost", 256, "failed", 1), ("invalid", 256, "failed", 1),
        ("server", 256, "failed", 1), ("wrong-status", 256, "failed", 1),
    ] + ([("timeout", 256, "failed", 1)] if timeout else []):
        calls.clear()
        if mode == "denied":
            activate("binary-upload-form-data")
        respond.payload = (bytes(range(256)) * (size // 256 + 1))[:size]
        respond.mode = mode
        result = illustration(call, kinds, credential)
        if mode == "denied":
            activate()
        assert result["file"]["status"] == "succeeded"
        receipt = result["upload"]
        assert receipt["status"] == status and len(calls) == count, (mode, receipt.get("error"), len(calls))
        if status == "succeeded":
            assert json.loads(receipt["itemsJson"]) == [PROJECTED]
        elif count:
            assert "may have succeeded" in receipt["error"], receipt["error"]
    calls.clear()
    foreign = json.loads(result["file"]["itemsJson"])
    for rows in [foreign, foreign*17, [{}]]:
        result = api.run(call, upload, dict(credential=credential, filename="a.png", contentType="image/png"), rows)
        assert result["status"] == "failed" and not calls
    print("Multipart bytes, grants, file ownership, limits and uncertain writes passed", flush=True)


def respond(method, path, headers, raw, calls):
    """Fixed responses independent of the plugin's operation table."""
    url = urlsplit(path)
    assert url.path.startswith(PREFIX)
    params = parse_qs(url.query)
    route = url.path.removeprefix(PREFIX)
    if method == "POST" and route == "media":
        assert params == {"_fields": [FIELDS]}
        check_multipart(headers, raw, respond.payload)
        calls.append((method, path, {}))
        if respond.mode == "timeout":
            time.sleep(32)
        return {"lost": (None, None), "oversized": (201, b"x"*65537), "invalid": (201, {}),
                "server": (503, {}), "wrong-status": (200, MEDIA)}.get(respond.mode, (201, MEDIA))
    calls.append((method, path, json.loads(raw) if raw else {}))
    if params.get("per_page") == ["25"]:
        if params["page"] == ["2"]:
            return 400, {"code": "rest_post_invalid_page_number"}
        return 200, [dict(id=i, name=label, title=dict(rendered=label), slug=f"slug-{i}")
                     for i in range(1, 26) for label in ["" if i == 3 else "Duplicate"]]
    if route == "posts" and method == "GET":
        assert params["per_page"] == ["10"]
        return 200, [], {"X-WP-TotalPages": "0"}
    if route in ("posts", "posts/7", "pages/7"):
        assert method == "POST"
        return (201 if route == "posts" else 200), dict(
            id=7, status="draft", slug="draft", link="https://example.org/post")
    assert params["_fields"] == [FIELDS]
    assert route in ("media", "media/19")
    if route == "media":
        return 200, [MEDIA], {"X-WP-TotalPages": "1"}
    return 200, MEDIA
