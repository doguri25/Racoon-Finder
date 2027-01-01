# AI keys and settings: how settings, secrets, curl and removal work today

The repository at `8e70e84` (v0.14.1). Nothing was built or run there; statements come from reading the code, from a probe of local curl 8.5.0 with a fake server and fake keys, and from the sources named. "UNSURE" marks what was not checked. "Proposal" marks a suggestion, not a fact. `rf-ui` = `crates/rf-ui/src`.

## 0. Short answers

| Question | Answer |
|---|---|
| Settings window? | None. Settings are submenus of 보기 ▸ 설정 (`rf-ui/state/view_menu.rs:348`, `Maker::settings()` :789). |
| Cheapest place for the AI settings | A `Modal` of the main window, like 바꾸기 and 압축하기. "AI에게 묻기" needs its own window, like the duplicates window. |
| Hidden text field | Exists: `Field` with `secret` (`crates/rf-ui/ui/widgets.slint:699`, :787, :790). |
| Secure store | None in code. Goes to `crates/rf-platform/src/secrets/`. |
| POST with a secret header through curl | Possible and tried: config on stdin (`-K -`). `rf-update`'s runner cannot do it as it is. |
| Who removes credentials at removal? | Nobody. INST-04 step (3) is not implemented. Needs a new cleanup action. |
| PRIV-02's list on screen | Shown nowhere. |
| Biggest risk | macOS Keychain with an ad-hoc signed app: after each update the system will probably ask again. |

## 1. Settings screen

### 1.1 The menu
- `rf-ui/state/view_menu.rs`: `ViewMenuFacts` :60 (`Default` :157), `UpdateFacts` :287, `view_menu(facts, &word, &key)` :307, `Maker::settings()` :789–890 (ends with the update submenu, a separator and the removal offer), `view_menu_words()` :1108 (must cover each new word).
- Items carry `"command:NAME"`; the glue is `rf-ui/controller/menus.rs` (keys :714, facts :785).
- `Controller::command(&self, name)` is at `rf-ui/controller.rs:4378`, with a `match name`. Simple windows are opened by `self.update(AppState::…)`.
- Proposal: `"command:ai-settings"` ("AI…") and the switch 교사 도구, both before the update submenu.

### 1.2 Way A (proposed for the settings): a Modal
`enum Modal` is at `rf-ui/dialogs.rs:42–69`. Follow `Modal::Convert(Box<ConvertDraft>)`:

| Step | Example |
|---|---|
| Variant, and the exhaustive matches | `dialogs.rs:56`, :85, :109 |
| `DialogKind` and view | `rf-ui/ui_bridge.rs:3369`; `controller.rs:6238` |
| Open / read draft | `state/convert.rs:268`, :286 |
| Callbacks | `controller/convert.rs` `connect(window, id)` |
| Clear typed secrets on close | `forget_texts(window)` in `controller/convert.rs` and `controller/pack.rs`: replaces the view but keeps `serial`, since a new serial would give the closing window the keys |
| Screen | `ui/convert-dialog.slint` (295 lines): `view.serial` change refills fields; Tab stops by hand (`stop`, `stops`, `go-to`, `passed-over`); the button stays off while an IME composes |
| Tests | `state/tests/convert.rs`; `controller/testkit.rs:45` `Bench`; `tests/ui_smoke.rs`; `tests/language_switch.rs` |

A Modal blocks the main window's keys, which is fine here.

### 1.3 Way B (for "AI에게 묻기"): an own window
`rf-ui/state/windows.rs` lists MAIN windows only; child windows are not in it. Places to touch, by the duplicates window:
- Maker `ui_bridge::new_dups_window()` `ui_bridge.rs:2405`; keys :2418; `follow_theme` :2675.
- `controller/dups.rs`: `show_dups` ~:317, `new_dups_window` :357. Worker `controller/newest.rs` (one slot, cancel token, numbered errands so late answers are dropped).
- `controller.rs`: field :2603; `Shared` kept size (`dups_kept`); `Effect::FindDups` in `apply` and `open_folder_window`; `reword_dups` :5415; `close_dups` :6010.
- `controller/persist.rs`: theme, density and font scale reach each window by a hand-written list (~:1060–1250); place kept at :478 and :743.
- `keys.rs`: `DupsKey` :981, `dups_key` :1002, `dups_shortcut` :1007, tables :1783–1816, command key :1433/:1590, tests :2128, :2221, :2341, :2743, :3404.
- `settings.rs`: minimum size :133, field :1156, default :1350, place :2417, `to_text` :2443.
- `i18n.rs`: `AREAS` (fixed length) ~:178, words-file list :1634, `MADE_BY` (fixed length) :2232 (only makers may build windows), names-in-messages :2430; `words.rs` and `words/<area>.rs`; `i18n/{ko,en}/<area>.ftl`.
- Also `controller/beside.rs:426`, `controller/eject.rs:199`.

Words: new Slint texts need `ui/tr.slint` and `TR_PROPERTIES`; a test demands that every `Tr.<name>` is shown somewhere (`i18n.rs` ~:2165).

### 1.4 The key field
- `Field` with `secret: true` shows dots and hides the value from screen readers (`widgets.slint:787`, :790). Used at `convert-dialog.slint:183`, :215, `pack-dialog.slint:356`, :376, `pdf-window.slint:477`. `password.slint` is a fuller example with the show switch.
- `rf_vfs::Password` (`crates/rf-vfs/src/provider.rs:199`) prints `Password(..)` in Debug, but derives `Clone`/`Eq` and is not wiped. Proposal: a separate `Secret` type with that Debug, no `Serialize`, no `Eq`, wiped on drop (`zeroize` 1.9.2 is in `Cargo.lock`, not a direct dependency).
- Slint strings cannot be wiped; clear the field as soon as the key goes to the worker.
- Proposal: one way only, UI to worker. Never fill the field with a saved key; show "saved". Showing the last 4 characters would need a read, i.e. possibly a Keychain question.

### 1.5 Settings file
`rf-ui/settings.rs`: `Settings` :1078, `Default` :1333, `to_text()` :2427, `or_default` :1775, `or_true` :1785, `migrate` :1925, `load` :2546, `SETTINGS_VERSION` = 3 :106 (new keys do not raise it). Table examples: `ArchiveSettings` :557, `RenameSettings` :603, `TransferSettings` :729.

Places per new value: (1) struct with the serde attributes, (2) `Default`, (3) `to_text()`, which lists fields by hand, (4) `Controller::snapshot()` `controller/persist.rs:691` if the value lives in `AppState` (it copies each value back by hand; forgotten there = not saved), (5) the round-trip test.

Proposal: table `[ai]` (on, service in use, model per service, folders never sent, kinds already explained, which services have a key) and top-level `teacher_tools` (off). Never the key. Unknown keys are kept in `extra` and written back, so a key someone types into the file by hand would stay there; do not read it.

"Which services have a key" in settings is only a hint: the store is the truth and can differ (settings copied to another PC, entry deleted in the system's own tool).

## 2. curl

### 2.1 Today (`crates/rf-update/src/fetch.rs`)
- `trait Fetch { fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, UpdateError>; fn save(&self, url: &str, to: &Path, max: u64) -> Result<(), UpdateError>; }` :43–49
- `Curl` :55 (`program`, `stop: Option<Arc<AtomicBool>>`), `find()` :62, `with_stop` :77, `curl_args(...)` :153, `https_only` :202, `finish` :236, `wait_or_stop` :285, `failure` :341, `candidates` :385/:402/:407 (absolute paths only: `%SystemRoot%\System32\curl.exe`, `/usr/bin/curl`, `/bin/curl`).
- Limits: GET 60 s :31, SAVE 30 min :34, poll 100 ms :40. Stop = kill + wait. No console window on Windows.
- Args: `-q` first, `--fail --silent --show-error --location`, https only (also after redirects), `--max-filesize`, `-o`, `-- url`. stdin and stdout are null, stderr is piped.
- Tests: no network. Missing program :448, `/bin/sleep` instead of curl :538, limits, stop. Callers use a fake `Fetch`.
- App side: `rf-ui/controller/update.rs` `System` (struct of fakeable functions), `stop() -> Stopping`, `Stopping::wait(STOP_WAIT)`.

### 2.2 Why it cannot be used as is
stdin is null (no place for the key); stdout is null (no stream); `--fail` drops the error body; `--location` follows redirects; GET only; `UpdateError::Network` carries curl's words and the address.

Proposal: new crate (e.g. `rf-ai`) with its own trait (one call: request, sink for pieces, stop flag) and its own runner. Share `candidates`, the no-window flag and the kill loop rather than copy them: make them `pub` in `rf-update`, or move them to a small crate. Give it an error type that holds a kind and a status number, never a body, header or address.

### 2.3 What the probe showed (curl 8.5.0, `127.0.0.1`, fake keys)

| Tried | Result |
|---|---|
| `-K -` with `header = "x-api-key: …"` on stdin | Works. `ps` shows no key. |
| Body in the same stdin config, `data-raw = "…"` | Works, with `\"`, `\\`, `\n` escapes. No temp file with document text needed. |
| No `--fail`, `-w '%{http_code} %header{retry-after}'` | 429 gives `429 7`, body kept, exit 0. |
| `--fail` / `--fail-with-body` | Body lost / body kept; both exit 22. |
| 307 without `--location` | Not followed, exit 0. The key goes nowhere else. |
| Streaming | With `-N` lines arrive as sent; without it all at the end. |
| `--max-time 1` during a stream | Exit 28 after part of the output. |
| `--max-filesize` on an answer without length | Stops, exit 63. |
| Connection refused | Exit 7; the text has host and port, no key. |
| **Key with a line break and `url = …`** | **curl contacted the other address.** |

So:
1. Check a key before storing AND before use: visible ASCII 0x21–0x7E only, no `"` or `\`, length limit. Trim surrounding space and line breaks from a paste first. Escape anyway.
2. Arguments: `-q -sS -N --proto =https --connect-timeout … --max-time … --max-filesize … -K -`. No `--location`, `-v` or `--trace`. The address is a constant.
3. Set `content-type: application/json`; the default is a form type.
4. Write stdin from its own thread and read stdout on another (config can be megabytes), with stderr on a third as now.
5. `--max-time` counts the whole answer; long answers need minutes. Proposal: an own "nothing came for N seconds" limit beside it.
6. Large bodies make curl send `Expect: 100-continue` (seen at 2 MB; the exact threshold was not checked); an empty `Expect:` header turns it off.
7. curl's stderr goes neither to the screen nor to a log; map exit codes (6, 7, 28, 35, 60) to own words.

### 2.4 Versions, proxy
- macOS 15.0/15.2: 8.7.1 with LibreSSL (curl mailing list 2025-01, MacPorts ticket 70764).
- Windows 11: third-party lists disagree (8.19 or 8.21 after the 2026 updates). UNSURE; an unpatched PC can be older.
- `%header{}` needs curl 7.84 and `--fail-with-body` 7.76 (from knowledge, not checked). Reading headers with `-D` avoids the first.
- Proxy comes from environment variables only. A school's proxy set in Windows or by PAC file is not used (from knowledge of curl; UNSURE in practice). The updater has the same limit. Word that failure well.

### 2.5 App end
`Controller::end_parts()` in `controller.rs` calls `update::stop()` "so that curl does not outlive the app" and puts it in `End`; `end_work` waits; `end()` does it again. Removal uses `end_parts()` too (`controller/removal.rs`, `removal_continue`). AI requests must join `End` in the same way, or curl with a key keeps running after quit or during removal. Answers come back with `windows::post_app`, as the asking window may be gone.

## 3. Secure store in `rf-platform`

Files: `crates/rf-platform/src/secrets/{mod,windows,macos,other}.rs`, registered in `lib.rs`. `unsafe` is allowed there. Proposal for the surface: `save(name, &Secret)`, `read(name) -> Option<Secret>`, `is_there(name)`, `forget(name)`, `forget_all()`, behind a trait so tests use a map. Names are built from `BUNDLE_ID` in `crates/rf-core/src/identity.rs`.

All calls go on a worker; on macOS they can wait for a system question.

### 3.1 Windows: Credential Manager
- `windows` 0.62.2 is a dependency (`crates/rf-platform/Cargo.toml:25`); add `Win32_Security_Credentials` (`Win32_Security` is on).
- `CredWriteW`, `CredReadW`, `CredDeleteW`, `CredEnumerateW`, `CredFree`. Type `CRED_TYPE_GENERIC` (1).
- Blob limit `CRED_MAX_CREDENTIAL_BLOB_SIZE` = 2560 bytes (from the crate source). Store UTF-8; cap keys far lower, e.g. 512 bytes (check against the three services' key lengths).
- `CRED_PERSIST_LOCAL_MACHINE` (2), not ENTERPRISE, which can roam. Meaning, and the `prefix*` filter of `CredEnumerateW`, are from knowledge; Microsoft's pages were not reachable. UNSURE.
- Any program of the same user can read generic credentials (from knowledge). It protects against reading files and backups, not against malware.

### 3.2 macOS: Keychain
- `objc2-security` 0.3.2 is in `Cargo.lock` only through another crate; add it directly with `SecItem`, `SecBase`. `SecItemAdd`, `SecItemCopyMatching`, `SecItemUpdate`, `SecItemDelete`. Class generic password, service `<BUNDLE_ID>.ai`, account = service name.
- Codes: not found -25300, duplicate -25299, auth failed -25293, no interaction -25308, cancelled -128, missing entitlement -34018.
- **The app is ad-hoc signed** (`.github/workflows/demo.yml:183–185`, `codesign --sign -`). Apple TN3137: the data protection keychain takes its access groups from entitlements that "must be authorized by a provisioning profile"; `SecItem` "defaults to targeting the file-based keychain", which uses access control lists. An ad-hoc app has no profile, so only the file-based keychain is left.
- Ad-hoc code has no stable identity across versions (Apple forum threads 795739, 734689, 98484, seen through search results). So after each update macOS will probably ask whether the app may use the item when it READS the key. Listing without data and deleting probably do not ask. UNSURE, needs a real Mac with two versions.
- Proposal: read only when the person starts an AI action, never at start or for a menu; explain the question beforehand; on refusal show a clear error with "enter the key again" (delete then add, so the new version owns the item); never retry by itself.

### 3.3 Linux and portable
- Linux: no store. Memory for this run only, no file.
- Portable (Windows): INST-06 forbids Credential Manager; REM-11 (`docs/PRD.md:415`) wants a file encrypted with a master password. Argon2 and ChaCha20-Poly1305 are in `Cargo.lock` but not direct dependencies. **Decision needed.** Cheapest for 1.0: keep the key in memory and ask again each run, and note REM-11 as not yet done for portable.
- Mode: `AppPaths::mode()` (`crates/rf-core/src/app_paths.rs:380`), `InstallMode` :53.

## 4. Complete removal

### 4.1 Today
- macOS: 완전 삭제… → `rf-ui/controller/removal.rs` → `removal::remove` (`rf-ui/removal.rs:209`) → `rf_ledger::run_cleanup` (`crates/rf-ledger/src/cleanup.rs:168`) → app to trash.
- Windows: `installer/windows/raccoon-finder.iss` :459–504 runs `raccoon-finder.exe --cleanup` → `apps/raccoon-finder/src/cleanup.rs` → the same `run_cleanup`.
- One step in `run_cleanup` therefore covers both. Portable calls no system backend.
- `CleanupAction` (`cleanup.rs:19`): `Revert`, `ClearDomain`, `Delete`, `RemoveIfEmpty`, `ListTemp`. `plan` :97, `ClearDomain` planned :107, run :198.
- `trait SystemBackend` `backend/mod.rs:15`; `clear_domain` :27 has a do-nothing default; macOS `backend/macos.rs:74`; fake `backend/fake.rs:171`.
- The plan is shown by `action_line` (`rf-ui/removal.rs:115`) and `--cleanup-plan`.

### 4.2 To add (Proposal)
1. `CleanupAction::ForgetSecrets`, after `Revert` and before `Delete` (INST-04's order), planned for installed copies only.
2. `SystemBackend::forget_secrets()` with a do-nothing default, real on Windows and macOS, counted in the fake.
3. A line in `action_line` and in `removal.ftl` (ko, en). It names no value.
4. Delete by own prefix, not by a list, so entries of older versions go too. "Nothing there" is success.
5. A failure goes into the report like any other; keep `report_lines` and the exit codes working.

`rf-ledger` depends on `rf-core` only, not on `rf-platform`. Either add that dependency (check for a cycle: `rf-platform` does not name `rf-ledger`), or pass the function in. Do not write the store twice.

INST-02 wants credential entries in the ledger. The ledger writes values to disk as JSON and has Debug, so a key must never be a ledger value. Proposal: treat own-prefix entries as the app's own data, like the preferences domain, and say so in the PRD.

Switching off an installed app by dragging it to the trash (macOS) leaves the entries, as INST-05 already says for everything else. The settings window needs its own "delete key".

CI: `demo.yml` ~:840–960 installs and removes on Windows. A check that no entry with the prefix is left (`cmdkey /list`) fits there, with a fake entry made by the job. Ordinary tests never touch the store.

## 5. Backup
- `.rfbackup` (BAK-01…07, `docs/PRD.md` 5.19) is not built. Today only removal makes copies: `removal::backups` (`rf-ui/removal.rs:162`) takes settings, collections, own theme and labels. No key is in any of them as long as settings hold none.
- BAK-02 lets secrets be included when encrypted. The rule for this work is that a key is never in a backup, so BAK-02 needs the exception "AI keys never".
- A restore on another PC brings "a key is there" without a key: check the store at first use and ask for the key.
- "Folders never sent" are paths: fine in settings, not in a log.

## 6. PRIV-02
`docs/PRD.md:628` allows network use in four cases and wants the list shown in the settings. No screen shows it (the only mentions are comments at `fetch.rs:6` and `lib.rs:1` of `rf-update`). AI is a fifth case. Needed: PRD text with the fifth case ("AI the person starts, with their own key, to the service they chose"), and the list on screen; the AI settings window or a small "네트워크 사용" item fits. Cases that are not built (OAuth, and remote until it is) should not be claimed.

## 7. What will get in the way
1. **Labels and tags in progress** (M3-07): changes `settings.rs`, `view_menu.rs`, `controller.rs`, `controller/menus.rs`, `i18n.rs`, `ui_bridge.rs`, `words.rs`, `ui/app.slint`, `ui_smoke.rs`. Start after it is merged; fixed-length arrays (`AREAS`, `MADE_BY`) will conflict.
2. Exhaustive matches, hand-written lists per window and the 100-line limit make a new window costly. One Modal and one window, not two windows.
3. Debug: every type that could hold a key needs a hidden Debug, including the request and the `Command` (std prints arguments; the key must not be there anyway).
4. `eprintln!` is the app's only log (`controller/update.rs` `log`). Write no service answer to it: error bodies can repeat part of a key or file names.
5. Error texts from the services shown to the person should be own words by kind, not the raw answer.

## 8. Order of work (Proposal)
1. `Secret` and `rf-platform::secrets` with a fake; removal step; PRD changes (PRIV-02, BAK-02, INST-02, REM-11 portable).
2. Runner in `rf-ai`, tested with a stand-in program and, for the arguments and config text, without running anything.
3. `[ai]` settings, menu item, Modal with keys, test button, model choice, list of network uses.
4. App-end and removal stop for running requests.
5. Features; then the own window for "AI에게 묻기".
6. By hand on a real Mac (update, Keychain question, refusal, removal) and a real Windows 11 PC (curl version, Credential Manager, removal).
