# WordPress for Wormation

WordPress 1.0.0 provides **WordPress** (`wordpress.content`) and **WordPress
Upload Media** (`wordpress.upload`). Use Wormation 0.62.0 or later across the
CLI, server, editor and workers, with plugin protocol 0.3.0 active.
Check the bundle against the GitHub release digest. On the standard HTTPS
port (443), the selected connection authorizes its own host. Leave the host
list empty. For a different port, approve the exact `host:port` (for example
`example.org:9443`) under **Manage capabilities** or **Additional tenant
hosts** when linking a development directory. Private sites also need the
installation administrator to allow their address for this tenant.

Approve a credential type and set **HTTPS site URL** on the credential,
e.g. `https://example.org/blog`, without `/wp-json`. Use a username
and WordPress application password, or a token if the site supports bearer
authentication. Select that **Connection** on each node. All reads, lookups,
writes and uploads use its URL, including the port and site path.
Use the site's canonical hostname, including `www` when required. The
worker does not follow redirects.

### Verify the connection

Use **Test connection** before running the flow and after rotating a password
or token. Both connection types send `GET /wp-json/wp/v2/users/me` under
the configured site path. WordPress requires sign-in for this endpoint.
**Public posts can load even with an invalid password.** Normal reads and
pickers use the requested resource directly, without a second sign-in request.

WordPress supports application passwords over HTTPS from version 5.6.
Generate one for the workflow under **Users → Profile → Application Passwords**.
Bearer tokens need a site extension that authenticates WordPress REST requests.
Enter just the token. Use an account with the least access needed: a contributor
can draft posts, an author can upload files and publish their own posts, and
editing pages or managing users requires additional permissions. A successful
connection test confirms sign-in only.

### Troubleshooting

- **401 or failed sign-in:** Check the username and application password or
  rotate the token. Check that the proxy forwards `Authorization`. Retest
  the connection even if listing posts works.
- **404:** Confirm the site URL, pretty permalinks, REST route and record ID.
  Exclude `/wp-json` from the saved site URL.
- **429:** Reduce the batch size or schedule requests farther apart. Respect
  the site's rate limit before running the flow again.
- **408 or 5xx:** Check WordPress, the proxy and their logs. After an interrupted
  write, inspect the post, user or media library before retrying. The server
  may have saved the change even when no receipt reached the workflow.

### Troubleshoot HTTP 403

Browser sign-in uses a session cookie. For Basic authentication, enter a
WordPress **Application Password** from the user's profile. A normal
interactive login does not verify REST access.

- **HTML access denial:** Check the web server, firewall and security plugin
  logs for the request time, method and `/wp-json/` route. A site can block
  the request before WordPress checks the account.
- **WordPress denied this operation:** Check the account's permissions for
  the specific resource. Verify that the server forwards the `Authorization`
  header if WordPress does not recognize the connection.
- **Access denied** without a more specific cause: check both REST API
  restrictions and account permissions before changing the user's role.

To try `smoke.json`, create an application-password credential named
`WordPress smoke account`, import the flow and confirm its connection.
Run with one empty item to list posts. The Edit Fields step reads
`{{ $json.id }}` and emits a `postId` for each post.

## Pick records by name

Choose **Resource** then **Operation**. The default lists posts. Create, get,
list or update posts, pages and users. Find categories and tags by search.
Find, get or update media. Enter positive IDs, use expressions such as
`{{ $json.id }}`, or choose **Look up**. Each search or page sends one
GET to WordPress. Check the slug and ID when names repeat. **Look up status**
filters posts or pages in the picker only. Select **Draft** to find drafts.
Selecting a record stores its ID. Check it again after changing connections.

Administrators approve each lookup separately: `choices:postId`, `choices:pageId`,
`choices:userId`, `choices:authorId`, `choices:categoryId`, `choices:tagId`,
`choices:mediaId` and `choices:featuredMediaId`. Only records visible to the
account are available. For MCP, obtain consent before `lookup_plugin_choices`.
If access is denied or **Next page** fails after a full final page of 25,
the existing ID stays in place. Manual IDs and expressions still work.

New posts and pages default to drafts;
updates keep the current status unless you explicitly select a new one.
Publishing takes effect when the node executes. User creation defaults to
subscriber and generates a fresh password; use WordPress password reset
to sign in. Updating a role replaces the current roles.

## Upload an image and create a draft

1. Produce a binary in the same run. Pass its `binary.id` to **WordPress
   Upload Media**. Set **Filename** and **MIME type** (defaults:
   `{{ $json.filename }}` and `{{ $json.contentType }}`). Use a basename
   of 1–255 UTF-8 bytes such as `cover.png` and a concrete type like `image/png`.
   Approve `binary-upload` and `binary-upload-form-data`. Each input sends
   one `file` part. Split inputs into groups of at most 16. The worker allows
   5,000,000 bytes per file and 64 KiB per upload response. Sites may allow less.
   When `binary.size` is present, an oversized file stops the whole group
   before any upload. The worker also checks the actual file size at dispatch.
2. Select **Media → Update media**, set **Media ID** to `{{ $json.id }}` and
   provide at least one nonblank change: alt text, title or caption. Media
   results contain `id`, plain-text `title`, `alt_text`, `mime_type` and
   `source_url`. The plugin never requests that URL.
3. Select **Posts → Create post**, enter a title or content and set **Featured
   image ID** to `{{ $json.id }}`. Choose an author if needed. Pages also
   accept author and featured image IDs. To use an existing image, select it
   in the picker and skip the upload and update.
4. For post categories and tags, choose **Single ID** to use a picker or
   **ID array** (default) for up to 100 positive integers, e.g. `[3, 8]`
   or `{{ $json.terms }}`. **An assignment replaces the whole set.** Leave
   blank to omit it. `[]` clears the set subject to WordPress defaults.

**Files may be public even when the post is a draft.** After a timeout,
server error or invalid receipt, check WordPress before retrying. If a
later step failed, reuse the existing attachment ID. The plugin never
automatically resends the file or deletes it.

## Sync edited articles (WordPress 5.7+)

Use **Schedule → Posts or Pages → Get all → deduplicate → index**. Choose
**All pages** and **Include editorial metadata**. Set **Modified after**
and **Modified before** to exclusive ISO 8601 date-times, e.g.
`2026-01-03T12:00:00` and `2026-01-03T12:10:00` in the site timezone.
Use either two site-local values or two values with explicit offsets.
WordPress filters `post_modified` in site time. With either bound the
plugin requests ascending modification order.

Capture the upper bound before starting. Overlap the next window with
the previous one and deduplicate by site, resource, `id` and `modified_gmt`.
Several records can share a timestamp. Advance the workflow's checkpoint
only after all pages and indexing succeed. Changes can shift page boundaries;
absence does not establish deletion. The plugin stores no cursor.

The metadata switch also works on Get. It adds `slug`, `status`, `modified`,
`modified_gmt`, `author` and `featured_media`, plus `categories` and `tags`
for posts. Leave it off to retain the original fields.

## Results and paging

Since 0.2.0, Get all and Find emit one item per
record in input and page order, including duplicates. An empty list emits
no items and skips downstream actions. Posts and pages expose `id`, `link`,
`title` and `content` with text extracted from HTML. Users expose `id`,
`link`, `name` and `slug`; categories and tags expose `id`, `name` and
`slug`. User passwords are excluded.

Enable **Grouped page** (`groupedPage: true`) to keep the 0.1.0 format:
one item per input containing `posts`, `pages`, `users`, `categories`,
`tags` or `media` and `nextPage`. For example, two matching tags give one item with
`tags: [{…}, {…}]`. An empty result gives `{"tags":[],"nextPage":null}`.
The setting is a fixed boolean, off by default. Get, Create and Update
ignore it and still return a single projected record or receipt. For example,
creating a draft returns `id`, `link`, `slug` and `status: "draft"`.

One page returns 10 records by default (1–25). With grouping, follow `nextPage` until
it is `null`. Without the WordPress `X-WP-TotalPages` header, One page
has no continuation. All pages (posts, pages, users and media) requires a consistent
total and combines the pages before emitting results. A malformed record
or inconsistent total fails that input without returning partial results.
Grouped All pages has `nextPage: null`.

Each HTTP response and JSON write body is limited to 2 MiB. All pages accepts
up to ten inputs and stops above 100 pages, 1,000 records or 2 MiB of
projected JSON per input. That byte count includes the grouped wrapper even
when returning individual items. Across all windows one execution is
limited to 100,000 output items and 16 MiB of serialized output, subject to
lower worker limits. It shares the worker deadline and 1,024-request budget.
Split large reads. Changes during pagination can shift results. Reads have
a 30-second ceiling. Writes and uploads use 29 seconds to leave time for a
warning. The worker deadline covers the entire invocation, so later items
can have less time. If the worker interrupts a run or an acknowledgement
is lost, check WordPress before repeating a write. Automatic retries are disabled.

## Upgrade from 0.3.3 to 1.0.0

Keep 0.3.3 and its credentials enabled for published flows and queued runs.
Install 1.0.0 alongside it. Approve the required credential types and only
the lookups and upload capabilities the flow uses. The new connection test
changes both credential definitions. Create and test a **new connection**
for 1.0.0, using the same site and account. In the draft upgrade review,
select the new connection for each WordPress node. The operations, settings,
output fields and grouping defaults are unchanged. Save, reopen and compare
a read before publishing. To roll back, restore the previous flow revision
with its old connection. Check for completed writes before any replay.

## Earlier upgrades to 0.3.x

Version 0.3.2 lets a credential supply its HTTPS host on port 443. Review
this change before enabling the new version if you previously relied on
a fixed list of allowed sites. The credential contract changed. Create a
new connection for this version and select it on each node. For a linked
project, use the WordPress credential marked **dev**. If an old node still
contains a different site URL, replace it in a draft and verify the site
before running it.

Version 0.3.1 adds the WordPress mark to the package and both nodes.
The [WordPress icon](assets/wordpress.svg) uses the [Simple Icons WordPress
path](https://github.com/simple-icons/simple-icons/blob/develop/icons/wordpress.svg).

Keep the old version, credentials and grants enabled for pinned flows and
queued runs. Install and approve 0.3.3 alongside the previous version. **All operations now
require a connection.** Keep anonymous workflows pinned to 0.2.0 until you
can provide one. In a draft select the new version, verify the site on the
new credential and remove any legacy `siteOrigin` from the configuration.
A conflicting old URL blocks execution. Select the matching resource before
saving non-post operations: missing `resource` defaults to `posts`.
Review lookup and upload grants, taxonomy modes and output mappings. Save,
reopen and compare direct and grouped reads before publishing.

For 0.1.0 mappings such as `{{ $json.posts[0].id }}` and
`{{ $json.nextPage }}`, enable **Grouped
page** and reopen the saved draft to verify them. To process each post
instead, use `{{ $json.id }}` and remove any array loop. Check the number of
downstream actions with multiple matches and no matches before publishing.
To roll back, restore the previous revision and its pin without replaying
writes. Native replacement continues to target the approved 0.1.0 package.

## Verification

Build the debug server and run `python3 crates/plugin-host/fixtures/mock_worker.py`
in the matching core checkout. With Docker available, run here. To use
another compatible server, set `WORMATION_SERVER` to its absolute path.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
actionlint
sh build.sh
wasm-tools component wit plugin.wasm
curl -fL https://github.com/wormation/plugin-wordpress/releases/download/v0.2.0/wordpress-0.2.0.wormation-plugin \
  -o target/wordpress-0.2.0.wormation-plugin
"${WORMATION_SERVER:-../../wormation/target/debug/wormation-server}" plugin pack \
  --manifest manifest.toml --component plugin.wasm --output target/wp.wormation-plugin
python3 -B parity.py --timeout
```

Use a fresh bundle path (`--bundle PATH` for parity) on repeat runs. The
SDK is pinned to 0.10.0 with `guest-v3` and `forms`; check for the
`wormation:node/node@0.3.0` export. The isolated worker sends requests to
loopback. Parity checks the installed component digest, imports and runs
the smoke flow, and saves and reopens drafts in both output modes. If a
local build has a different digest, use `--export-smoke target/smoke.json`
to verify it with a matching temporary flow. Refresh the checked-in
`smoke.json` with `--export-smoke smoke.json` using the verified GitHub CI
candidate and its extracted `plugin.wasm` in a separate directory. Keep the
development link pointed at the local build.

Parity verifies the published 0.2.0 digest and exercises a draft upgrade
and rollback. Override its location with `--previous PATH`. Run
`python3 -B crates/plugin-host/fixtures/retirement.py --wordpress PATH` in
core with the published **0.1.0** bundle for historical native replacement.
Add `--marketplace` to parity only for published bundles.

Releases use the [Wormation release action](https://github.com/wormation/plugin-release-action) on version tags matching the package manifest.
