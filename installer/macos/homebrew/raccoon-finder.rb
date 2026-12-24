# The Homebrew cask of the app (INST-05): the template of the file for a tap, which each release
# fills in with its version and the SHA-256 of its disk image. No tap has it yet.
#
# The app's own removal (its menu ▸ Remove Raccoon Finder Completely…) also puts back what the app
# changed in the system, such as the file viewer other apps use. `zap` cannot do that: it deletes
# the files alone. A test (apps/raccoon-finder/src/cask.rs) holds the paths to the app's.
cask "raccoon-finder" do
  version "0.0.0"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/doguri25/Racoon-Finder/releases/download/v#{version}/RaccoonFinder-demo-#{version}-macos-arm64.dmg"
  name "Raccoon Finder"
  desc "Dual-pane file manager"
  homepage "https://github.com/doguri25/Racoon-Finder"

  livecheck do
    url :url
    strategy :github_releases
  end

  auto_updates true
  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Raccoon Finder.app"

  uninstall launchctl: "io.github.doguri25.RaccoonFinder.resident",
            quit:      "io.github.doguri25.RaccoonFinder"

  zap trash: [
    "~/Library/Application Support/io.github.doguri25.RaccoonFinder",
    "~/Library/Caches/io.github.doguri25.RaccoonFinder",
    "~/Library/LaunchAgents/io.github.doguri25.RaccoonFinder.resident.plist",
    "~/Library/Logs/io.github.doguri25.RaccoonFinder",
    "~/Library/Preferences/io.github.doguri25.RaccoonFinder.plist",
  ]
end
