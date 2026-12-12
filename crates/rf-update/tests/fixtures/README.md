# Fixtures of `rf-update`'s tests

- `releases.json`: GitHub's answer to `GET /repos/{owner}/{repo}/releases`, trimmed (fewer
  fields, short bodies, no `author` or `uploader`). Newest first: a draft (`v0.8.0`), a tag that
  is not a version (`v0.7.2-rc.1`), a pre-release with a signed list (`v0.7.1`) and a release
  without one (`v0.7.0`). The checksums of the packages are made up, and the packages have the
  names the release job gives them now (`rf_update::package_for`), the app's current name in
  them; the repository's name in the URLs is its own.
- `openssl/`: signed lists made by OpenSSL 3.0, as the release job makes them
  (`openssl pkeyutl -sign -rawin -inkey <key> -in update.json -out update.json.sig`):
  - `update.json` for 0.7.1, the release `v0.7.1`'s own;
  - `update-0.7.2.json`, a list that says another version than its release's tag;
  - `update-0.6.0.json`, a list for a version below the running one;
  - each with its 64-byte `.sig`.

  **`openssl/test-key.pub.pem` is a throwaway test key, not the update key**
  (`installer/update/update-key.pub.pem`). Its private half was made with
  `openssl genpkey -algorithm ed25519` for these signatures only and deleted right after: it is
  not in the repository or anywhere else. The tests check that these lists verify with the test
  key and fail with the update key. When the packages' names changed (PRD Q1), the lists were
  signed again in the same way with a new test key, whose private half was deleted too.

`.gitattributes` keeps every file here byte for byte on every system.
