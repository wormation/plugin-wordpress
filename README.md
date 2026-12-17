# WordPress for Wormation

Use `wordpress.content` with protocol 0.3 activated on Wormation v0.30.0
or later. Check the bundle against the GitHub release digest. Approve the
exact HTTPS authority (including non-default ports). For a private site,
the installation administrator must also allow the address for this tenant.

Enter the site URL, e.g. `https://example.org/blog`, without `/wp-json`.
Leave the credential empty for public reads. For authenticated reads and
all writes, approve the appropriate credential type and save the same site
URL with either a username and application password or a bearer token.
Import `smoke.json`, replace the example site and run with one empty item
to list public posts.

Create, get, list or update posts, pages and users. Find categories and
tags by search. Use positive IDs. New posts and pages default to drafts;
updates keep the current status unless you explicitly select a new one.
Publishing takes effect when the node executes. User creation defaults to
subscriber and generates a fresh password; use WordPress password reset
to sign in. Updating a role replaces the current roles.

One page returns up to 25 rows and `nextPage`. For posts, pages and users,
All pages accepts up to ten inputs and stops with an error above 100 pages,
1,000 records or 2 MiB of projected JSON per input. The invocation shares
the worker deadline and 1,024-request budget. Split large reads. Changes
during pagination can shift results. Each request has a 30-second ceiling.
After a lost acknowledgement check WordPress before repeating a write.
Automatic retries are disabled.

## Verification

Run `cargo test --locked`, `sh build.sh`, then `wormation-server plugin pack
--manifest manifest.toml --component plugin.wasm --output target/wp.wormation-plugin`.
Build the debug server and run `python3 crates/plugin-host/fixtures/mock_worker.py`
in the matching core checkout. Here run `python3 -B parity.py --timeout`.
The isolated worker sends requests to a loopback fixture. Add `--bundle PATH
--marketplace --migration` for the published asset and matching replacement catalog.

Releases use the [Wormation release action](https://github.com/wormation/plugin-release-action) on version tags matching the package manifest.
