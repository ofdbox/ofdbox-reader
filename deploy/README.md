# Web deployment

The reader is a static bundle: `ui/dist` after `npm run build:web`. It is served by nginx
under a path prefix (`/ofdbox/` by default).

Nothing in this directory knows *which* host it deploys to. The host, the account and the
site path live in a `.deploy/target.env` file in the workspace root (outside every
repository), and `scripts/deploy-web.ps1` reads it. See `.deploy/README.md` there.

```
<site>/                      # site directory, owned by the deploy account after provisioning
  index.html                 # stable name  -> Cache-Control: no-cache
  sw.js                      # stable name  -> Cache-Control: no-cache, cache name stamped per build
  manifest.webmanifest
  assets/                    # content-hashed -> Cache-Control: immutable, max-age=1y
  fonts/                     # stable names -> max-age=1h
  icons/
```

## What the account needs

The point of `provision.sh` is that the hosting account gets **write access to exactly one
directory** and nothing else. It cannot edit nginx configuration, cannot reload the service,
and cannot touch anything outside the site directory.

| Step                                                       | Needs root | Frequency |
| ---------------------------------------------------------- | ---------- | --------- |
| `chown -R <account>:www-data <site>`                        | yes        | once |
| Install `/etc/nginx/snippets/ofdbox.conf` + one `include` line | yes    | once |
| `nginx -t && systemctl reload nginx`                        | yes        | once (only when the snippet changes) |
| Upload a build (`tar` over `ssh`)                           | **no**     | every release |
| Prune stale hashed assets                                   | **no**     | every release |

If the site directory must stay `root`-owned, the equivalent is an ACL instead of a `chown`:

```bash
setfacl -R -m u:<account>:rwX <site>
setfacl -R -d -m u:<account>:rwX <site>   # inherit on new files
```

## Provisioning (once, as root)

```bash
cd deploy
sudo bash provision.sh <site> <account> www-data
# e.g. /var/www/html/ofdbox  <deploy-account>
```

It is idempotent. It backs up `sites-available/default` to `default.ofdbox.bak`, inserts the
`include` line into the existing `server` block, validates with `nginx -t`, and reloads. When
`nginx -t` fails it restores the backup and exits without reloading, so a broken config is
never left on disk.

Rollback, as root:

```bash
rm -f /etc/nginx/snippets/ofdbox.conf
cp -a /etc/nginx/sites-available/default.ofdbox.bak /etc/nginx/sites-available/default
nginx -t && systemctl reload nginx
```

The snippet is written for the stock Ubuntu layout (`root /var/www/html;` in `default`). On a
host that uses its own `server` block, include it there instead; every location in it is
absolute under `/ofdbox/`, so no other change is needed. A different server (Caddy, for
example) needs the same four rules: redirect the bare prefix, `no-cache` for `index.html` and
`sw.js`, one-year `immutable` for `assets/`, and an SPA fallback to `index.html`.


## Deploying

From the repository root:

```powershell
pwsh ./scripts/deploy-web.ps1                 # build wasm + ui, upload, verify
pwsh ./scripts/deploy-web.ps1 -SkipBuild      # upload the current ui/dist
pwsh ./scripts/deploy-web.ps1 -DryRun         # package only, no upload
pwsh ./scripts/deploy-web.ps1 -Config <path>  # explicit target file
```

The script refuses to upload when the engine is smaller than 4 MB, which is what a build
without the wasm engine looks like.

## Why `sw.js` is stamped

`ui/public/sw.js` ships `const CACHE = 'ofdbox-reader-build'`. `scripts/stamp-sw.mjs` runs at
the end of `npm run build` and replaces it with a content hash of the whole build output,
e.g. `ofdbox-reader-CoPHQhVg`. Two consequences:

- the worker's byte content changes on every release, so browsers actually install it;
- `activate` drops the previous cache, and navigations are network-first, so a returning
  visitor never keeps an `index.html` that points at pruned assets.

Without the stamp, `sw.js` is identical across releases and the first worker installed wins
forever.

## Checking a deployment

```bash
curl -sI http://<host>/ofdbox/                 # 200, Cache-Control: no-cache
curl -sI http://<host>/ofdbox/assets/*.js      # immutable, max-age 1y
curl -s  http://<host>/ofdbox/sw.js | head -5  # stamped cache name
curl -sI http://<host>/ofdbox/assets/*.wasm    # application/wasm
curl -s -o /dev/null -w '%{size_download}\n' -H 'Accept-Encoding: gzip' \
     http://<host>/ofdbox/assets/*.wasm        # ~1.79 MB instead of 5.67 MB
```

## Preview without any permission

nginx can run unprivileged on a port above 1024 with its whole prefix in `$HOME`. This is
useful to show a build before the host is provisioned:

```bash
nginx -p ~/ngt -c ~/ngt/local.conf          # server { listen 8080; root ~/www; include .../ofdbox.conf; }
```

No root, no systemd, no firewall change (any high port is reachable from the LAN). It does
not survive a reboot and should not replace the port 80 site.
