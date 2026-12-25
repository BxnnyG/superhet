# Version and updates

ADR-0037. Superhet shows which version it runs, checks GitHub for newer releases and, if you set up
the optional updater, can apply them from the admin console.

## Where the version is

- Settings menu (account block): `Superhet <version>`; admins also see an `Update` badge when a
  newer release exists.
- Admin console, **About and updates**: version, kind (release, development build of `main`,
  local build), git revision, build date, link to the release notes.
- `GET /api/v1/version` (no login): `{"version":"0.1.0-alpha.4"}`. Everything else is admin-only:
  `GET /api/v1/admin/updates`.
- Logs of `superhet-api`, `superhet-worker`, `superhet-pluginhost` at start.

The identity is baked in at image build time (`SUPERHET_VERSION`, `SUPERHET_GIT_SHA`,
`SUPERHET_BUILD_DATE`, `SUPERHET_BUILD_KIND` Docker build args). A local `cargo build` reports
`<crate version>+dev`.

## Open tabs after an update

A tab keeps the web UI it was loaded with. It asks `/api/v1/version` when it starts, when an
event socket reconnects and when the tab becomes visible again (at most once a minute for the
latter). If the server runs another version, every user sees a dismissible notice with a
**Reload** button; the page never reloads on its own, so recording and listening go on. A part of
the UI (or the audio worklet) that the new server no longer has leads to the same notice.

## Update check

**Privacy:** when enabled, the api contacts `api.github.com` (the release list of the Superhet
repository) every 6 hours. It is a conditional request (`If-None-Match`), usually answered with
`304`. Nothing about your installation is sent except a `User-Agent: superhet/<version>`. Applying
an update through the updater additionally downloads the release's `compose.yaml` from
`github.com`, and your Docker host pulls the images from `ghcr.io`.

- Switch: admin console, About and updates, "Check for new releases" (default on).
- `SUPERHET_UPDATE_CHECK=off|on` in `.env` fixes the switch (the UI then shows it disabled).
- Channel: automatic (a stable build follows stable releases, pre-release builds see
  pre-releases), or fixed to stable / pre-releases. A development build of `main` (the `edge`
  image) is never offered a release.
- A failing check backs off (15 minutes, doubling, up to 6 hours) and shows its error in the UI.
- `SUPERHET_UPDATE_API_URL` (testing only) points the check at another server.

Release notes are shown as text with a small Markdown subset; HTML in them is never interpreted.

## Updating by hand

Always available, needs no extra setup. The UI prints the exact commands for the release; they
are the documented ones:

    cd <your install directory>
    curl -fsSL https://github.com/BxnnyG/superhet/releases/download/v<version>/install.sh | SUPERHET_VERSION=v<version> sh -s -- --update

`install.sh --update` fetches the release's `compose.yaml` (checksum verified, old one saved as
`compose.yaml.bak`), pulls and runs `docker compose up -d`. `SUPERHET_VERSION` selects the release;
without it the script follows the channel in `.env`.

## One-click updates: the updater service

> **Security.** The updater mounts the Docker socket. **Access to the Docker socket is root on the
> host.** It is off by default and you opt in knowingly. It has no published port, is reachable
> only from `superhet-api` on the internal network and only with a shared secret, and it accepts
> exactly one request: "update to this released version number". Do not enable it if you do not
> accept that trade-off; the manual commands above do the same thing.

### Set up

1. A token in `.env` (new installs have it; `scripts/gen-secrets.sh` creates it too):

       echo "SUPERHET_UPDATER_TOKEN=$(openssl rand -hex 24)" >> .env

2. The absolute path of the install directory (compose.yaml and .env), mounted at the same path:

       echo "SUPERHET_INSTALL_DIR=$(pwd)" >> .env

3. Start the profile:

       docker compose --profile updater up -d

   The default image is `ghcr.io/bxnnyg/superhet-updater` with the tag of `SUPERHET_TAG`.
   `SUPERHET_UPDATER_IMAGE` overrides it.

4. Restart the api so it reads the token: `docker compose up -d superhet-api` (a new install
   already has it). About and updates then shows the update button.

To remove it again: `docker compose --profile updater down superhet-updater` (or just drop the
profile) and delete the token line.

### What an update does

1. The admin presses **Update** and confirms. The api writes a **logical backup** (same format as
   the scheduled one, `docs/backup.md`) into `SUPERHET_UPDATE_BACKUP_DIR` (`/data/backups`, the
   `backups` volume). If that fails the update does not start unless you confirm "update without a
   backup". The backup is sealed with `SUPERHET_BACKUP_PASSPHRASE` if set.
2. The api asks the updater for the release the check offers (nothing else is accepted) and logs
   `system.update_start` in the audit log.
3. The updater downloads the release's `compose.yaml` and its sha256 and checks them, **resolves the
   new file and refuses it if it asks for more host access than the running one** (see "Trust
   boundary"), runs `docker compose config` and `docker compose pull` with the new tag (a failure
   here changes nothing), writes `SUPERHET_TAG=<version>` into `.env`, and runs
   `docker compose up -d --wait` for every service except itself. If that fails it restores `.env`
   and `compose.yaml` and starts the previous version again.
4. The page shows the steps and the output, says "restarting" while the api is replaced, and
   confirms when `/api/v1/version` reports the new version. Press **Reload now** afterwards to
   load the new web interface.

The updater itself is not recreated (that would kill the job). It gets its new image the next
time you run `docker compose --profile updater up -d`.

Limits: it updates installs made from the release bundle (`install.sh`, release `compose.yaml`). It
refuses when `.env` sets `SUPERHET_IMAGE` (an override of the image). Extra compose files are
honoured through `COMPOSE_FILE` in `.env`. `SUPERHET_TAG` is pinned to the exact version after an
in-app update; set it to `next` or `latest` again if you want to follow a channel by hand.

### Trust boundary

The updater runs what a release's `compose.yaml` says, as root-equivalent. The checksum
(`compose.yaml.sha256`) is published in the same release as the file, so it only proves that the
download was not damaged. **Whoever can publish a release of the repository, or take over its
GitHub account or the `ghcr.io/bxnnyg` images, can ship an update that your host runs.** That is
the same trust you give `install.sh --update`, plus the images themselves. The updater limits the
damage a hostile *compose file* can do; it cannot judge the *code* in the images.

Before anything is pulled or replaced, the updater resolves the new file
(`docker compose config --format json`, all profiles) and compares it with the resolved file that
runs now. It refuses the update (and logs why in the job output, without environment values) unless:

- every image is `ghcr.io/bxnnyg/<name>:<the version being installed>`, or a repository the stack
  already uses (postgres, nats ...; a new tag of those is fine); nothing is built;
- no service is `privileged` and none adds `cap_add`, `security_opt`, `devices`,
  `device_cgroup_rules`, `group_add`, `volumes_from` or published `ports` that it does not have
  today;
- no service gets a host bind mount it does not have today, and `superhet-updater` keeps exactly
  its mounts (the Docker socket and the install directory);
- `network_mode`, `pid`, `ipc`, `uts`, `userns_mode` and `cgroup` stay as they are today;
- top-level volumes, networks, configs and secrets that reach the host (driver options, external
  resources, `file` / `environment` sources) stay as they are today.

A release that really needs one of these (a new device, say) has to be installed by hand once:
`install.sh --update` shows the new `compose.yaml` diff as `compose.yaml.bak` and you decide.

**Not verified: build provenance.** GitHub publishes Sigstore attestations for the image build, but
checking them needs a verifier (`gh attestation verify`, `cosign`) that the updater image does not
carry, and a pure-Rust verifier (`sigstore` crate with its TUF and Fulcio chain) is far from light.
So the updater does not prove that an image was built from this repository's workflow. If you want
that, verify the image yourself before pressing the button, for example
`gh attestation verify oci://ghcr.io/bxnnyg/superhet:<version> --repo BxnnyG/superhet`.

Hardening of the updater container itself (`compose.yaml`): `no-new-privileges`, all capabilities
dropped except `DAC_OVERRIDE` (to write the install directory whoever owns its files), a read-only
root file system with a tmpfs for `/tmp`, no published port, the Docker CLI image pinned by digest
(Dependabot's docker ecosystem bumps it).

### Rolling back

An update can be undone only up to the database. **Rolling back does not undo database
migrations**: the new version may have changed the schema, and an older version can refuse to start
against it or misbehave. Images and `compose.yaml` are easy to go back; the data is the problem.

1. Find the backup that was written just before the update: the audit log entry `system.update_start`
   names it (`details.backup`), the file is `superhet-backup-<date>-<time>.zip` (`.zip.enc` when sealed
   with `SUPERHET_BACKUP_PASSPHRASE`) in the `backups` volume. Copy it out:
   `docker compose cp superhet-api:/data/backups/<file> .`
2. Put the old version back: set `SUPERHET_TAG=<previous version>` in `.env`, restore `compose.yaml.bak`
   if the compose file changed, and run `docker compose pull && docker compose up -d`.
3. If the old version starts and works, you are done; the database kept the new schema, which is usually
   compatible with the immediately preceding version but not guaranteed.
4. If it does not start (migration mismatch): `docker compose down`, **delete the database volume**
   (`docker volume rm superhet_postgres-data`, this destroys all data not in a backup), start the old
   version (it creates an empty database), create the first admin again with the setup token and import
   the backup (Admin, Backup, passphrase if sealed; accounts keep their passwords only if the backup was
   made with credentials, `docs/backup.md`). Recordings and the decoder history are not part of the
   default backup. For an exact rollback of the whole database take an offline copy with
   `scripts/backup.sh` before updating and restore it with `scripts/restore.sh`.

### Environment

| Variable | Service | Meaning |
| --- | --- | --- |
| `SUPERHET_UPDATER_TOKEN` | api, updater | shared secret, at least 16 characters |
| `SUPERHET_UPDATER_URL` | api | default `http://superhet-updater:8077`; empty disables the button |
| `SUPERHET_INSTALL_DIR` | updater | absolute install directory (default `/opt/superhet`) |
| `SUPERHET_UPDATER_IMAGE` | compose | override the updater image |
| `SUPERHET_UPDATE_CHECK` | api | `off` / `on` fixes the check switch |
| `SUPERHET_UPDATE_BACKUP_DIR` | api | where the pre-update backup goes (default `/data/backups`) |
| `SUPERHET_UPDATER_LISTEN`, `_PROJECT`, `_DOCKER`, `_RELEASE_BASE`, `_SERVICE` | updater | listen address, compose project, `docker` binary, release asset base URL, own service name (tests and unusual setups) |

## API

| Route | Role | Purpose |
| --- | --- | --- |
| `GET /api/v1/version` | none | `{"version"}` |
| `GET /api/v1/admin/updates` | admin | build, check status, newer releases (notes), manual commands, updater state |
| `PUT /api/v1/admin/updates/settings` | admin | `{"enabled"?, "channel"?: "auto"\|"stable"\|"prerelease"}`; `409 locked` when `SUPERHET_UPDATE_CHECK` is set |
| `POST /api/v1/admin/updates/check` | admin | check now (throttled to one per 10 s) |
| `POST /api/v1/admin/updates/apply` | admin | `{"version","skip_backup"?}`; `409 not_offered`, `busy`, `updater_unavailable`, `backup_failed` |
| `GET /api/v1/admin/updates/job` | admin | the updater's current or last job (`state`, `step`, output `lines`) |

The updater's own API (`:8077`, bearer token, internal network only): `GET /healthz`,
`GET /v1/status`, `POST /v1/update {"version"}`, `GET /v1/job`.
