# Deployment and releases

This covers what ships: the sync server (`crates/nisaba-server`) with the web client, and the desktop app (`apps/desktop`), which runs the same server inside it. See [Architecture](architecture.md) for how they fit together.

## What gets built

| Artifact | Built by | When | Updates |
|---|---|---|---|
| `ghcr.io/nickmarcha/nisaba-server:edge` | `server-image.yml` | Every push to `main` | Komodo or `docker compose pull` |
| `ghcr.io/nickmarcha/nisaba-server:latest`, `:X.Y.Z`, `:X.Y` | `server-image.yml` | Tag `vX.Y.Z` | Same |
| Windows installer `Nisaba_X.Y.Z_x64-setup.exe` | `release.yml` | Tag | Updates itself from GitHub Releases |
| Windows MSI | `release.yml` | Tag | Manual |
| Windows portable `Nisaba_X.Y.Z_x64_portable.zip` | `release.yml` | Tag | Manual. Unzip anywhere and run `Nisaba.exe`; needs WebView2, which Windows 11 has. |
| Linux AppImage | `release.yml` | Tag | Updates itself from GitHub Releases |
| Linux `.deb` and `.rpm` | `release.yml` | Tag | Package manager |
| AUR `nisaba-bin` | `release.yml` | Tag | `paru -Syu` / `yay -Syu` |

`ci.yml` runs on every push and pull request:

- **Web client:** builds it and runs the browser end-to-end tests against the server.
- **Core library** and **Sync server:** fmt, tests and clippy.
- **Desktop (Linux):** builds the page, then fmt, clippy and tests for the desktop crate (including `tests/embedded.rs`, which starts the server the way the app does), then the same browser tests against that server (`npm run test:desktop`).
- **Desktop (Windows):** `cargo check` of the desktop crate.

## Access token

The server requires `NISABA_TOKEN` on `/api` and `/sync`. Anyone with the token can read and change every note, so treat it like a password. Generate one with:

```sh
openssl rand -hex 32
```

- **Web client:** open `https://<server>/#token=<token>` once. The page stores it and removes it from the address bar.
- **Desktop app:** open Settings, and under "Sync with a server" enter `https://<server>` and the token in their own fields. The app keeps the token in a file in its data folder that only your user can read (see [Architecture](architecture.md#desktop)). An address with `?token=` in it is refused, so the token does not end up in logs.

Without `NISABA_TOKEN` the server logs a warning and accepts everyone. Only do that on a machine nobody else can reach.

## Agents (MCP)

Agents such as Claude Code reach the notes at `https://<server>/mcp`. Give each one its own token: in the web client open Settings, and under "Agent access" pick a name, read only or read and write, and optionally a folder. The token is shown once, with the command to add it to Claude Code:

```sh
claude mcp add --transport http nisaba https://<server>/mcp --header "Authorization: Bearer <agent token>"
```

Agent tokens only open `/mcp`, and revoking one in Settings stops it at once. The main `NISABA_TOKEN` also works there, with full access. Changes an agent makes show in each note's history under the token's name. The desktop app's local server changes port on every start, so point agents at the server it syncs with. More in [the server README](../crates/nisaba-server/README.md#agents-mcp).

## Self-hosting with Docker Compose

```sh
cd deploy
cp .env.example .env        # set NISABA_TOKEN
docker compose up -d        # http://127.0.0.1:8765 on this machine only
```

Notes are stored in the `nisaba-data` volume. Set `NISABA_IMAGE_TAG=edge` to follow `main` instead of releases.

### Reaching it from other devices

**Tailscale** is the simplest. Devices on your tailnet can reach it and nothing else can.

1. In the Tailscale admin console, enable HTTPS certificates (DNS page) and create an auth key.
2. Put the key in `.env` as `TS_AUTHKEY`.
3. Run `docker compose --profile tailscale up -d`.
4. Open `https://nisaba.<your-tailnet>.ts.net/#token=<token>`.

If the host already runs Tailscale, skip the profile and run `tailscale serve --bg --https=8765 http://127.0.0.1:8765` on the host instead.

**Cloudflare Tunnel** gives a public hostname without opening ports.

1. In Cloudflare Zero Trust, create a tunnel and copy its token into `.env` as `CLOUDFLARE_TUNNEL_TOKEN`.
2. Add a public hostname for the tunnel that points to `http://nisaba:8765`.
3. Run `docker compose --profile cloudflare up -d`.

The token check protects the notes, but the login page and the server are then on the open internet. Adding a Cloudflare Access policy for the hostname (allow your own email) puts a second lock in front. The desktop app cannot pass Access's browser login, so use Tailscale for the desktop app, or add an Access service token later.

## HomeServer (Komodo)

`deploy/homeserver.compose.yaml` follows the conventions of the other Komodo stacks: Komodo clones the repo, secrets live in `/media/BigStorageDisk/nisaba/`, data lives on the NVMe, and the image comes from GHCR.

One-time setup, as `nick`:

1. **Image access.** After the first `server-image.yml` run, open the `nisaba-server` package on GitHub (Packages tab) and set its visibility to public. Alternatively, keep it private and make sure `docker login ghcr.io` has been done as `nick`.
2. **Folders and secrets:**

   ```sh
   sudo install -d -o 10001 -g 10001 /home/nick/services/nisaba/data
   sudo install -d -m 700 /media/BigStorageDisk/nisaba
   echo "NISABA_TOKEN=$(openssl rand -hex 32)" | sudo tee /media/BigStorageDisk/nisaba/.env >/dev/null
   sudo chmod 600 /media/BigStorageDisk/nisaba/.env
   ```

   uid 10001 is the user inside the container.
3. **Port.** The stack publishes `127.0.0.1:4410`. Check it is free with `ss -tlnp | grep 4410` and change both places in the compose file if not.
4. **Komodo stack.** Add an entry to `/media/BigStorageDisk/komodo/resources.toml` modelled on Susdi's, then run the sync. Roughly:

   ```toml
   [[stack]]
   name = "nisaba"
   [stack.config]
   server = "<same server as susdi>"
   repo = "NickMarcha/Nisaba"
   branch = "main"
   run_directory = "deploy"
   file_paths = ["homeserver.compose.yaml"]
   auto_update = true
   ```

   Check the field names against Susdi's entry; this snippet was not tested against Komodo. With `auto_update`, Komodo pulls `:edge` when a new image appears. Switch the compose file to `:latest` to follow releases only.
5. **Tailnet access:**

   ```sh
   tailscale serve --bg --https=4410 http://127.0.0.1:4410
   ```

   Then open `https://homeserver.tail08dfa.ts.net:4410/#token=<token>`. The token is in `/media/BigStorageDisk/nisaba/.env`.
6. **Cloudflare (optional).**
   1. Create a tunnel and save `TUNNEL_TOKEN=...` in `/media/BigStorageDisk/nisaba/cloudflared.env`, mode 600.
   2. Uncomment the `cloudflared` service in the compose file.
   3. Route the public hostname to `http://nisaba:8765`.

Back up `/home/nick/services/nisaba/data/main/` (the workspace's SQLite file and its Markdown copy) the same way as the other SQLite stacks. Images built before the December 2026 rebuild stored notes in `/data/sync.db` in the old prototype format. The new server ignores that file and starts empty; it can be deleted once nothing in it is needed.

## Making a release

```sh
node scripts/set-version.mjs 0.1.0   # updates Tauri config, Cargo.toml, package.json and lockfiles
git commit -am "Release v0.1.0"
git tag v0.1.0
git push && git push origin v0.1.0
```

`release.yml` then does the following:

1. Checks that the tag matches the app version.
2. Creates a draft release.
3. Builds Linux on Ubuntu 22.04 (for older glibc) and Windows, signing the updater files. The window's page is the web client, so each build first compiles `crates/nisaba-core` to WebAssembly (the wasm32 target and the `wasm-bindgen` version from `crates/nisaba-core/Cargo.lock`), then `tauri build` runs `npm run build -w @nisaba/web`.
4. Adds the portable zip.
5. Publishes the release.
6. Pushes the new `PKGBUILD` to the AUR.

`server-image.yml` builds `:latest` and `:X.Y.Z` from the same tag.

To try the installers locally, run `npm run build:desktop`. Without `TAURI_SIGNING_PRIVATE_KEY` it builds the MSI and NSIS installers and then stops at signing the updater files, which is expected. `npx tauri build --no-bundle` (in `apps/desktop`) builds only the exe.

Installed copies find updates through `releases/latest/download/latest.json`, which only points at published releases. Drafts are invisible to the updater until `release.yml` publishes them.

### Keys and secrets

| Secret | What it is | Local copy |
|---|---|---|
| `TAURI_SIGNING_PRIVATE_KEY` | Signs updater files. Its public key is in `tauri.conf.json`. | `~/.tauri/nisaba-updater.key` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Password for that key | `~/.tauri/nisaba-updater.key.password` |
| `AUR_SSH_PRIVATE_KEY` | Pushes to the AUR | `~/.ssh/aur_nisaba` |

Back up the updater key and its password, for example in a password manager. If the key is lost, installed copies can no longer verify updates, and users have to reinstall once with a build that carries a new public key.

### AUR setup (once)

1. Create an account at https://aur.archlinux.org if you don't have one.
2. Add the contents of `~/.ssh/aur_nisaba.pub` under My Account, SSH Public Key.
3. The first release creates the `nisaba-bin` package. On CachyOS, run `paru -S nisaba-bin`, and later updates arrive with `paru -Syu`.

The AUR job is skipped with a notice if `AUR_SSH_PRIVATE_KEY` is unset.

### Windows SmartScreen

The Windows builds are not code-signed, so SmartScreen warns on first run ("More info", then "Run anyway"). Code signing needs a certificate and is not set up.
