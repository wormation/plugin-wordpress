# WordPress for Wormation

Use `wordpress.content` with protocol 0.3 activated on Wormation v0.30.0
or later. Check the bundle against the GitHub release digest. Approve the
exact HTTPS authority (including non-default ports). For a private site,
the installation administrator must also allow the address for this tenant.

Enter the site URL, e.g. `https://example.org/blog`, without `/wp-json`.
Leave the credential empty for public reads. For authenticated reads and
all writes, approve the appropriate credential type and save the same site
URL with either a username and application password or a bearer token.
Import `smoke.json`, replace the example site (including the port) and run
with one empty item to list public posts. The Edit Fields step reads
`{{ $json.id }}` and emits a `postId` for each post.

Create, get, list or update posts, pages and users. Find categories and
tags by search. Use positive IDs. New posts and pages default to drafts;
updates keep the current status unless you explicitly select a new one.
Publishing takes effect when the node executes. User creation defaults to
subscriber and generates a fresh password; use WordPress password reset
to sign in. Updating a role replaces the current roles.

## Results and paging

**Breaking change in 0.2.0:** Get all and Find now emit one item per
record in input and page order, including duplicates. An empty list emits
no items and skips downstream actions. Posts and pages expose `id`, `link`,
`title` and `content` with text extracted from HTML. Users expose `id`,
`link`, `name` and `slug`; categories and tags expose `id`, `name` and
`slug`. User passwords are excluded.

Enable **Grouped page** (`groupedPage: true`) to keep the 0.1.0 format:
one item per input containing `posts`, `pages`, `users`, `categories` or
`tags` and `nextPage`. For example, two matching tags give one item with
`tags: [{…}, {…}]`. An empty result gives `{"tags":[],"nextPage":null}`.
The setting is a fixed boolean, off by default. Get, Create and Update
ignore it and still return a single projected record or receipt. For example,
creating a draft returns `id`, `link`, `slug` and `status: "draft"`.

One page returns up to 25 records. With grouping, follow `nextPage` until
it is `null`. Without the WordPress `X-WP-TotalPages` header, One page
has no continuation. All pages (posts, pages and users) requires a consistent
total and combines the pages before emitting results. A malformed record
or inconsistent total fails that input without returning partial results.
Grouped All pages has `nextPage: null`.

All pages accepts up to ten inputs and stops above 100 pages, 1,000 records
or 2 MiB of projected JSON per input. Across all windows one execution is
limited to 100,000 output items and 16 MiB of serialized output, subject to
lower worker limits. It shares the worker deadline and 1,024-request budget.
Split large reads. Changes during pagination can shift results. Each request
has a 30-second ceiling. After a lost acknowledgement check WordPress before
repeating a write. Automatic retries are disabled.

## Upgrade from 0.1.0

Keep the old version, credentials and grants enabled for pinned flows and
queued runs. Install and approve 0.2.0 separately. In a draft select the
new version and check the site and credential. For existing mappings such
as `{{ $json.posts[0].id }}` and `{{ $json.nextPage }}`, enable **Grouped
page** and reopen the saved draft to verify them. To process each post
instead, use `{{ $json.id }}` and remove any array loop. Check the number of
downstream actions with multiple matches and no matches before publishing.
To roll back, restore the previous revision and its pin without replaying
writes. Native replacement continues to target the approved 0.1.0 package.

## Verification

Build the debug server and run `python3 crates/plugin-host/fixtures/mock_worker.py`
in the matching core checkout. With Docker available, run here:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
actionlint
sh build.sh
wasm-tools component wit plugin.wasm
../../wormation/target/debug/wormation-server plugin pack \
  --manifest manifest.toml --component plugin.wasm --output target/wp.wormation-plugin
python3 -B parity.py --timeout
```

Use a fresh bundle path (`--bundle PATH` for parity) on repeat runs. The
SDK is pinned to 0.3.0 with `guest-v3`; check for the
`wormation:node/node@0.3.0` export. The isolated worker sends requests to
loopback. Parity checks the installed component digest, imports and runs
the smoke flow, and saves and reopens drafts in both output modes. If a
local build has a different digest, use `--export-smoke target/smoke.json`
to verify it with a matching temporary flow. Refresh the checked-in
`smoke.json` with `--export-smoke smoke.json` for the verified candidate.

Add `--previous PATH` with the published 0.1.0 bundle to exercise an upgrade
and rollback in the disposable tenant. Run `python3 -B parity.py --migration
--bundle PATH` separately with that old bundle for the native replacement
catalog. Add `--marketplace` only for published bundles.

Releases use the [Wormation release action](https://github.com/wormation/plugin-release-action) on version tags matching the package manifest.
