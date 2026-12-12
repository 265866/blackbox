# Maintain blackbox

This page is for the repository's owner. It lists the work that needs the owner's rights, in the
order it comes up: setting up the repository, releasing, changing an answer, updating trellis and
renewing the release token.

## Before the first push

The release workflow runs on every push to `main`, so set the repository up before you push.
Commit the generated project on a branch named `main` (`git init --initial-branch main`), then:

1. Create the repository on GitHub as public, as you answered, without pushing:

   ```sh
   gh repo create 265866/blackbox --public --source .
   ```

   [Change an answer](#change-an-answer) says what making it private changes.

2. Set the repository up. The recipe needs `gh` signed in as an admin of the repository, and the
   just version the project pins, since an older just can't read the `justfile`. On Windows, run
   it in Git Bash:

   ```sh
   cargo binstall just@1.59.0
   just setup-github
   ```

   It allows squash merging only, with the pull request's title and description as the commit, so
   the title becomes the commit on `main`. GitHub ends that title with the pull request's number,
   ` (#12)`, which the release workflow reads to find the release pull request, so changing
   `squash_merge_commit_title` from `PR_TITLE`, or allowing other merges, is a rule change that
   must change its "Find whether this push releases" step with it. It creates the `release` label
   that release-plz puts on its pull request.

   It sets the repository's description to the `description` answer without its backticks, which
   GitHub would show as typed. With a `topics` answer, such as `[rust, cli]`, it sets the
   repository's topics to exactly that list, so people can find it by topic. Without one, it
   leaves GitHub's topics as they are.

   It adds the Actions policy that allows `pull_request_target` for `rule-changes.yml`; without
   it, a public repository doesn't run the rule-change check, and no pull request gets the "Rule
   changes stand alone" status. It turns on private vulnerability reporting, which
   [SECURITY.md](../SECURITY.md) points to.

   Then it protects `main` with a ruleset: no deleting or force-pushing `main`, no change without
   a pull request, and three required checks from GitHub Actions: `PR title`, `CI passed` and the
   "Rule changes stand alone" status. A ruleset can require checks that haven't run yet, so `main`
   is protected from the first push. `CI passed` passes only when every other CI job passes, so
   the required checks stay the same when CI gains or loses a job. The `Release build` checks
   come from another workflow and run only when a pull request changes what goes into a release,
   so they aren't required.

   Running it again sets the same values and creates nothing twice. `just setup-github --dry-run`
   prints each `gh` call instead of running it.

3. Install the [Renovate app](https://github.com/apps/renovate) on the repository. Each week it
   opens one pull request with the crate updates other than major ones, and one for each major
   update. The toolchain, tool, action and image pins arrive with trellis updates.

4. Create a [fine-grained token](https://github.com/settings/personal-access-tokens/new) for
   this repository only, with read and write access to contents and to pull requests. A pull
   request that `GITHUB_TOKEN` opens starts no `pull_request_target` workflow, so without the
   token the release pull request never gets the "Rule changes stand alone" status and can't
   merge. Store it as the `RELEASE_PLZ_TOKEN` secret:

   ```sh
   just set-release-token
   ```

   It asks for the token without echoing it, and stores it only once the token passes
   `just check-release-token`. That check reads the repository with the token, which says whether
   the token's account may push, then asks GitHub to create a branch and a pull request from
   requests missing their required fields. A fine-grained token without the permission a request
   needs gets refused before GitHub reads the request, so the answers show the token's own
   permissions, and nothing is created. It also warns when the token expires within 14 days. The
   release workflow runs the same check before it updates the release pull request.

5. Check the settings. `just check-github` reports each one as ok or wrong, and fails if any is
   wrong. It checks that the `RELEASE_PLZ_TOKEN` secret exists, but GitHub never shows it a
   secret's value, so the token's access is left to the check in step 4. A missing `main` ruleset,
   one that isn't active and one that anything may bypass are each wrong, and so are a description
   or topics that differ from the answers. Without a `topics` answer, topics on GitHub are only a
   note, which gives the command that records them as the answer.
   On Windows, run it in Git Bash too:

   ```sh
   just check-github
   ```

6. Push `main`:

   ```sh
   git push --set-upstream origin main
   ```

## Each release

release-plz keeps a release pull request open with the next version and its `CHANGELOG.md` entry.
Merging it releases that version, with that entry as the release notes;
[release.yml](../.github/workflows/release.yml) does the rest. Before 1.0, a `feat` or a `!` bumps
the minor version and a `fix` the patch version. A release pull request whose changes are all
test-only code, such as screenshot capture code, ships users nothing new, so it can wait open until
a change that ships joins it. To ship:

1. To reword an entry, edit `CHANGELOG.md` on the release pull request's branch, as the last step
   before you merge: the next merge to `main` closes the release pull request and opens a new one
   without the edit. To make a release a minor one, change the version on that branch too: in the
   root `Cargo.toml`, in `Cargo.lock` and in the `CHANGELOG.md` heading.
   At the first release, release-plz leaves out each commit that changed only a crate that
   `changelog_include` in `release-plz.toml` lists: it adds those crates' commits only after a
   release tag. It leaves out each commit that changed only a deploy kit in the root `deploy/` at
   every release. On the release pull request's branch, add to the new section of `CHANGELOG.md`
   an entry for each commit that this prints and the section lacks; it also prints commits that
   changed the main crate too, which the section has:
   `git log --format=%s -- crates deploy ':!crates/blackbox'`. Every type is left out, not
   only `feat` and `fix`. Put each under `### Added` for a `feat`, `### Fixed` for a `fix`, and
   `### Other` for any other type, such as a `test` or a `refactor`, and write it as release-plz
   writes the others: `feat(core): parse dates (#12)` becomes `- *(core)* parse dates (#12)`. Later
   releases list the crates' commits without the edit, but never the root kit's: add those to the
   release's section of `CHANGELOG.md` on each release pull request's branch by hand, from
   `git log --format=%s <previous release tag>..HEAD -- deploy`. The first release after you add a
   crate comes out as a patch when only that crate changed, and its notes can repeat older entries;
   delete those. Renaming the main crate stops the release workflow with an error that says what to
   do by hand.
2. Under each breaking change, from a commit marked `!` or with a `BREAKING CHANGE:` footer, write
   what users must do before they upgrade. Edit `CHANGELOG.md` on the release pull request's
   branch, as in step 1. [Stability](stability.md) promises users this note.
3. Merge the release pull request once its checks pass. Its CI runs `just policy-release`, which
   fails on what `just policy` only notes: a `**To write:**` prompt left in the README or a page,
   or a README without an opening paragraph.
   So the first release fails until the README is written. Run `just policy-release` to see
   what is left. The release workflow runs it again before it tags or publishes anything, on the
   pushes release-plz releases as `release-plz.toml` sets it up: from a pull request whose branch
   starts with release-plz's default `pr_branch_prefix`, `release-plz-`, with
   `release_always = false`. Changing either there is a rule change that must change the
   condition in `.github/workflows/ci.yml` and `.github/workflows/release.yml` with it. The
   workflow finds that pull request from both GitHub's list of a commit's pull requests and the
   ` (#12)` that ends the squash merge's subject, when that pull request was merged as that very
   commit, since the list can lag just after a merge. A number GitHub has no pull request for,
   such as an issue's, doesn't count; any other failed lookup stops the release.

   If the check fails before release-plz, nothing is released: write what it names on a branch
   whose name starts with `release-plz-`, such as `release-plz-readme`, and merge its pull
   request, which releases the version the release pull request set.

   If release-plz releases a push the check missed, the check runs after it, before anything is
   built or published. If it fails there, release-plz has already pushed the `vX.Y.Z` tag. A
   re-run checks the same commit, and a later merge releases nothing, since release-plz skips a
   version whose tag exists. Release it one of two ways:

   - Delete the tag, `git push origin :refs/tags/vX.Y.Z`, then merge the fix from a
     `release-plz-` branch, which releases that version again.
   - Merge the fix as usual, move the tag to its commit,
     `git push --force origin <commit>:refs/tags/vX.Y.Z`, then re-run that commit's Release
     workflow, which builds and publishes the tag.

   Merge no other pull request until the release workflow's **Tag** job finishes. A pull request
   merged before then can get no release pull request until the next push to `main`.
4. If a later job fails, re-run the failed jobs. They pick up from the same tag.

### Keep releases verifiable

Changing a name that [Stability](stability.md#names-that-stay-the-same) lists breaks users'
scripts, links and the commands they copied from Install and Verify a release.

## Rename a crate

To move a crate to another directory, rename `crates/<old>` to `crates/<new>` with `git mv`,
change nothing inside it, and fix the `path` of each dependency on it. `just rule-changes` counts
the moved files as neither rules nor code, so this is a code pull request. Outside `crates/`, only
the crate's row under Layout in `CONTRIBUTING.md` names its directory. Fix that row in a rules
pull request after the move.

GitHub's merge doesn't follow a moved directory, though git's does. When the move and another
open pull request that changes any file in the moved crate both branched before either landed,
GitHub refuses to merge whichever of the two lands second, and refuses its "Update branch" too,
with a merge conflict. Update that pull request's branch on your machine and push it:

```sh
git switch <branch>
git fetch origin
git merge origin/main
git push
```

Its diff then holds only its own change, at the crate's new path, and its checks run again.

To rename a crate's package, use three pull requests. A rules pull request adds the new name to
`internal_dependencies` as a key with the old name's list, and beside the old name in each list
of `internal_dependencies` and `restricted_crates` that holds it. It also adds the new name to
`changelog_include` in `release-plz.toml`, and to `build_script_crates` if the crate has a build
script. If the crate is itself a key of `restricted_crates`, the first rules pull request removes
that key, and the last adds it back under the new name. A code pull request then changes the
package's `name`, each dependency on it and each path that names it in code. A last rules pull
request removes the old name's key and the old name from each list. Move the directory and rename
the package in separate pull requests.

This doesn't cover the package `blackbox`, which carries the project's name. Rule files
name it too: the root `Cargo.toml`, `dylint.toml`, the release configuration, the justfile and
the workflows. So renaming it changes rules and code together. To rename it, follow "Name and
kind" under [Change an answer](#change-an-answer).

## Keep a package away from some crates

`restricted_crates` in `[workspace.metadata.policy]` of the root `Cargo.toml` maps a package to
the workspace crates that may depend on it, directly or through any other package. A crate that
must build without a UI toolkit then can't reach one through a new dependency. `just policy` fails
every other crate that reaches the package, with the path. It also fails a key that lists crates
but matches no package, so a misspelled key can't pass while it restricts nothing. An empty list
lets no crate reach the package, and may name one no crate depends on yet, to keep the first
dependency out. Each list names every crate that may reach its package, so where a UI crate
depends on GPUI beside `blackbox`, list it too. The setting is a rule, so add or change it
in a rules pull request:

```toml
[workspace.metadata.policy.restricted_crates]
"git+https://github.com/zed-industries/zed" = ["blackbox"]
"gpui" = ["blackbox"]
"gpui-*" = ["blackbox"]
```

A key takes one of three forms:

- **A package name**, such as `gpui`. It matches in any letter case, as crates.io does, and reads
  `-` and `_` as one, as Cargo does.
- **A name prefix** ending in `*`, such as `gpui-*`. It matches the same way, so `gpui-*` also
  covers `gpui_macros`.
- **A source**, starting with `git+`, `registry+` or `sparse+`. It matches every package from the
  same repository however the URL is written. The scheme, a `user@`, a port, a query such as
  `?branch=main`, a fragment, a trailing `/` or `.git`, a percent-escape of a letter, digit, `-`,
  `.`, `_` or `~`, and letter case, in the path too, don't matter. The kind does, so a `git+` key
  never matches a registry's packages. The repository must match whole, so
  `git+https://github.com/zed-industries/zed` doesn't match `zed-fork` or `zed2`. Cargo writes
  every crates.io package's source as `registry+https://github.com/rust-lang/crates.io-index`,
  whichever protocol fetched it.

A crate reaches a package through:

- its own normal, build and dev-dependencies, and the normal and build dependencies of each
  package they bring, workspace crates included. A dependency's own dev-dependencies don't count,
  since they aren't built for the crate.
- every platform's dependencies, such as `[target.'cfg(windows)'.dependencies]`, whichever system
  runs the check.
- features as the whole workspace turns them on. `cargo metadata` resolves one graph, with every
  feature of every workspace crate on and each package's features unified across the workspace.
  So a crate that uses a package without the feature that brings a restricted one still fails
  when another crate turns that feature on, and the check errs toward failing. Move the code
  behind that feature into a crate of its own, so the crate that must stay clear doesn't depend
  on it.

## Extend what trellis generates

Each of these is a place trellis leaves to the project, so you never edit a file it generates.
An update leaves them alone.

- **What the builds need.** The `build` answer, a YAML mapping, changes CI's and the release's
  builds without an edit to the workflows. `libc: gnu` builds for Linux with glibc instead of
  musl, for a program that links system libraries such as GTK, WebKitGTK or Vulkan, which musl
  can't; [Install](install.md) then says which systems the release runs on. `setup: true` runs
  `.github/setup-build.sh` in CI's build jobs and the release's, on every runner before the
  build, with the runner's system in `RUNNER_OS` and the target in `TARGET`. In CI it runs right
  after the checkout, before the cache is restored, so it can free the disk space the cache and
  the build need, and before `just` and the pinned toolchains are installed, so it can't use
  either. trellis writes a starter that installs nothing, and an update never overwrites your
  version. It can install packages with `sudo apt-get`, free disk space, or download a toolchain
  component such as Xcode's Metal compiler; a step that fails fails the build, with its output. It
  is a rule, like the workflows, and `just actionlint` shellchecks it. `timeout` raises those
  jobs' limit from 60 minutes. Set the answer and fill in the script in one rules pull request:

  ```sh
  uvx copier update --defaults --vcs-ref=:current: --data 'build={libc: gnu, setup: true, timeout: 90}'
  ```

  The answer replaces the whole mapping, so repeat every key you keep.
- **Release files.** The `release` answer, a YAML mapping, changes what a release attaches.
  `files` maps each target triple to the names of its files, with `{version}` for the version,
  and `release/package.sh`, which you write, writes exactly those files for its target; the
  release build replaces trellis's archive with them, and the release attests and publishes them
  with the rest. [Install](install.md), [Verify a release](verifying-releases.md) and
  [Stability](stability.md) then list those names, so changing one breaks your users as
  "Keep releases verifiable" says. `checksums` names the checksums file, `name` starts the release's
  title, and `env` sets environment variables for the release's `cargo build` only. Each value is a
  string, quoted if YAML would read it as a number, a boolean, a date or null, such as `"1"`, and
  may hold a `${{ }}` expression, such as `APP_RELEASE: "${{ inputs.ref && '1' || '' }}"`, which is
  set only when the release workflow, not a pull request, runs the build. The script runs with bash,
  Git Bash on Windows, from the repository's root on each target's runner, after the build, with
  these variables:

  | Variable | Holds |
  | --- | --- |
  | `TARGET` | The target triple. |
  | `VERSION` | The version, such as `1.4.2`. |
  | `BINARY` | The program the release built, relative to the root. |
  | `NOTICES` | The license notices, `target/THIRD-PARTY-LICENSES.html`, which the build can read too. |
  | `DIST` | The empty directory, an absolute path, to write the files to. |
  | `STAGING` | For a target with an installer, the empty directory, an absolute path, to stage the files it installs in; unset for any other target. |

  The build fails unless `DIST` then holds exactly the names `files` lists for the target, each a
  file with contents, and fails for a target `files` doesn't list, so give a new platform's files
  in the same update that adds it. The script runs with `-e`; it must not write `dist/`, which the
  release publishes whole. For the build to read the notices, give it their absolute path, such as
  `APP_LICENSES: "${{ github.workspace }}/target/THIRD-PARTY-LICENSES.html"`; a
  build script reads a relative path from its crate's directory.

  Git Bash turns an argument that starts with `/` into a path, so call a Windows program with
  `MSYS_NO_PATHCONV=1`, and give it paths through `cygpath -w`.

  The script is a rule, like the workflows, and `just actionlint` shellchecks it. Write it, then
  set the answer in the same rules pull request, with files for each of the project's targets.
  This is a starter, not the project's current answer: it names one archive per target, so put in
  the names your script writes, and every key of a `release` answer the project already has:

  ```sh
  uvx copier update --defaults --vcs-ref=:current: \
    --data 'release={checksums: SHA256SUMS.txt, files: {
      x86_64-pc-windows-msvc: ["blackbox-{version}-x86_64-pc-windows-msvc.zip"]
    }}'
  ```

  The answer replaces the whole mapping, so repeat every key you keep.
- **Windows installer.** Blackbox uses an administrator install under
  `%ProgramFiles%\blackbox\bin` with an optional recorder. Keep the AppId in
  `.copier-answers.yml` unchanged. The build runs `release/test-path.iss` against isolated
  registry keys and `release/test-installer.ps1` on a fresh hosted Windows runner.
  When updating the template, keep the installer test step before artifact upload.

  The `release` answer's `installer` key gives a Windows target an installer,
  which the release builds with Inno Setup and publishes as one of its files. By default it installs
  for the current user alone, under `%LOCALAPPDATA%\Programs`, without administrator rights, with
  one Start menu entry, an optional desktop entry and an entry in Windows' installed apps, and it
  runs silently with `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`, so the program can update itself.
  To add one, generate an AppId once, with `uuidgen` or, in PowerShell, `New-Guid`, and give it
  without braces. The AppId must never change and must never be copied from another project: Windows
  finds the installed program by it. Give every Windows target the same one, which the answer's
  check requires: the x64 installer also runs on ARM64 Windows, and two AppIds would give one user
  two installs and two uninstall entries. `copier update` refuses an answer, passed or typed at its
  prompt, whose `app_id` differs from the one `.copier-answers.yml` holds for that target. It
  doesn't compare when the update also passes `project_name`, as `--data-file .copier-answers.yml`
  does, and it can't catch an edit to that file, an installer moved to another target with a new
  AppId in one update, or one removed and later added back with another AppId. A first `copier copy`
  that asks for the project's name and gets an installer answer typed at the prompt may print a
  harmless `MissingFileWarning`. `file` names one of the target's `files`, ending in `.exe`, and
  `name`, optional, is the name the installer shows, the answer's `name` by default:

  ```sh
  uvx copier update --defaults --vcs-ref=:current: \
    --data 'release={checksums: SHA256SUMS.txt, files: {
      x86_64-pc-windows-msvc: ["blackbox-{version}-x64-setup.exe"]
    }, installer: {
      x86_64-pc-windows-msvc: {app_id: <GUID>, file: "blackbox-{version}-x64-setup.exe"}
    }}'
  ```

  Like the release files above, that's a starter: add the project's other targets and keys. trellis
  then writes `release/installer.iss`, the installer's Inno Setup script, which every update
  rewrites, and `release/installer-custom.iss` once, which it includes and an update never touches.
  The custom file holds what is particular to the program: `[Code]`, such as an uninstaller that
  waits while the program runs, which it can tell by a mutex the program creates; `[InstallDelete]`
  for the files an older version installed that a newer one doesn't, which an upgrade otherwise
  leaves; `[UninstallDelete]` for files the program writes; a mutex name; the icon, with
  `SetupIconFile`; and extra `[Run]` entries, such as starting the program after an install. Inno
  Setup refuses a `[Setup]` directive set twice, so the custom file changes the three installer.iss
  lets it with a `#define`: `CloseApplications`, `SetupMutex` (such as the mutex an earlier
  installer used) and `PrivilegesRequired`. `#define PrivilegesRequired "admin"` installs for every
  user, under Program Files, and asks for administrator rights, for a program that sets up a
  service or a driver. Under it, a silent update that starts without those rights still asks for
  them, so a program running as a user can't update itself unattended, and `{localappdata}` and
  the other user folders in the custom file name the folders of whoever approved the prompt.
  Choose it before the first release: an admin installer doesn't find an earlier per-user install,
  so a user who had one gets two. Then change the install page's sentence that says it installs for
  you alone without administrator rights. For a target with an installer, `release/package.sh`
  stages the files to install in `STAGING`, with `blackbox.exe` at its top, and writes
  only the target's other files to `DIST`; the build then compiles the script with the pinned Inno
  Setup and writes the installer to `DIST`. An update that drops the `installer` key deletes both
  files, the custom file too; git history keeps it.

  An upgrade closes the running program first, without asking in a silent install. Windows can't
  close a process without a window, so when one of the program's processes has none, such as a tray
  helper or a background worker, the installer rolls back, keeps the installed version and exits
  with 5. Either give that process a hidden top-level window that exits on `WM_ENDSESSION`, or add
  `#define CloseApplications "force"` to the custom file, which kills it without warning. The silent
  uninstaller, `unins000.exe` in the install folder, returns about half a second before the folder
  is gone, so a script that checks the folder waits for it.

  The installer isn't signed, so Windows SmartScreen warns about it when it comes from a browser,
  until users choose **More info** and **Run anyway**; a download through `gh`, `curl` or the
  program's own updater gets no warning. trellis's tests install, upgrade and uninstall on
  GitHub's Windows runners, which run elevated, so they don't prove a standard user's install. A
  program that pins its repository's ID to verify updates stops updating when the repository
  moves, and users then install the next version by hand.

- **Deploy kit.** Keep the scripts and units that install and run it on a host in
  `crates/blackbox/deploy/`. release-plz counts only the commits that change a file in a
  crate's directory, so a commit that changes only a kit there, such as
  `fix(deploy): restart the service after an install`, gets a release of its own and a line in
  its notes. The kit's files are code, and `just policy` runs shellcheck on its scripts; "Send a
  change" in [CONTRIBUTING.md](../CONTRIBUTING.md#send-a-change) says which files there stay
  rules. A release archive doesn't hold the kit.

  `just policy` checks a kit in the root `deploy/` the same way, but release-plz ignores it: a
  commit that changes only that kit releases nothing, and its fix ships with the next release of
  the crate. Add the fix's line to that release's notes by hand, in `CHANGELOG.md` on the release
  pull request's branch, as [Each release](#each-release) says. Moving the kit is optional, and a
  root kit keeps working. Leave it at the root when a host runs it from a clone of the repository,
  such as a unit that runs `deploy/pull.sh` in the checkout, since the host's first deploy after
  the move would look for the old path. To move the kit into the crate, open one pull request that
  moves it:

  ```sh
  git mv deploy crates/blackbox/deploy
  ```

  `just rule-changes` leaves out the kit's code, the files that aren't rules by their names, when
  each keeps its path in the kit, its bytes and its mode. The kit's rule files, such as an
  `action.yml` or a `*.just` module, count as rules at both paths, as a workflow or justfile
  outside the kit that names its path does when it changes, such as a workflow's
  `uses: ./deploy` or a justfile's `import 'deploy/tasks.just'`. Change those paths in the same
  pull request, in the kit's rule files too, and the pull request is a rules change. Fix the
  links to the kit in the README and the pages under `docs/` in the same pull request too, such as
  `[deploy/](../deploy)`: `just links` fails the move otherwise, and those files are neither rules
  nor code, while `CONTRIBUTING.md` and `docs/style.md` are rules. A code file added, removed or
  changed in it makes it no longer a move, so the kit's code counts at both paths and mixes with
  its rules, and so does a code file outside the kit, such as a crate's source that names
  `deploy/`, which goes in a code pull request instead.

  The kit sits two directories deeper after the move, so a kit file that names the old place,
  such as `deploy/install.sh` in a unit, or that climbs out of the kit with `..`, such as
  `cd "$(dirname "$0")/.."`, an `EnvironmentFile=` path through `deploy/../.env` or a link to
  `../docs/` in the kit's own README, reaches somewhere else with the same bytes, and a Markdown
  link out of the kit fails `just links` at the move. Since changing a kit file in the move's pull
  request makes it no longer a move, make those references independent of the kit's place in a
  code pull request first: a script that needs the repository's root finds it with
  `git -C "$(dirname "$0")" rev-parse --show-toplevel` or takes it as an argument rather than
  counting `..`, a command runs from the kit's own directory, and a link out of the kit is a full
  URL. A host file that names a path in the checkout, such as that `EnvironmentFile=`, can't be
  made independent, which is a reason to keep the kit at the root. Crate code that reaches into
  the kit by a relative path, such as `include_str!("../../../deploy/app.service")`, stops
  building at the move, so drop that path in the same code pull request, with any other code
  outside the kit that names it. Then the move is renames alone, beside the links in the docs
  and the rule files that name the kit. It doesn't count as a move when:

  - the root keeps a `deploy` entry, or the kit's code also lands in a second crate;
  - the root or `crates/` holds an entry that a case-insensitive file system reads as the same
    name, or the crate's name isn't plain ASCII;
  - the crate already held a `deploy` entry before the move;
  - the kit holds a symbolic link, a submodule or a `Cargo.toml`, or a member's `build` key names
    a file in it;
  - git checks its code out differently at the new place, or a `.gitattributes` anywhere is
    spelled in other letters;
  - in a run on the working tree, either place, or a `.gitattributes` anywhere, has an
    uncommitted change.

## Change an answer

To change an answer, keep the trellis version and pass the new value, such as the platforms:

```sh
uvx copier update --defaults --vcs-ref=:current: --data 'platforms=[linux, macos]'
```

or the processors Linux and Windows build for, `x86_64` and `aarch64` (ARM64):

```sh
uvx copier update --defaults --vcs-ref=:current: --data 'architectures=[x86_64]'
```

The change is a rule change, so it can't also change code. Once it merges, run `just check-github`
on `main`, and `just setup-github` if it reports a wrong setting. Changing the platforms or
architectures needs nothing on GitHub, since `CI passed` covers whatever platforms CI runs. Some
answers also change what GitHub needs:

- **Description and topics.** `just setup-github` sets them on GitHub from the answers, such as
  `--data 'topics=[rust, cli]'`.
- **Visibility.** A private repository costs more to run and lacks some of what a public one has.
  Protecting its `main` needs GitHub Pro or a paid organization plan, and its CI draws on the
  account's included Actions usage, where macOS and Windows runners cost more than Linux ones.
  [Actions billing](https://docs.github.com/en/billing/concepts/product-billing/github-actions) has
  GitHub's rates. Its releases aren't attested, because without GitHub Enterprise Cloud, GitHub
  attests release files only in public repositories. GitHub takes private vulnerability reports only
  in public repositories, so a private repository's `SECURITY.md` sends reports to issues.

  To make the repository private, first merge the change that
  `uvx copier update --defaults --vcs-ref=:current: --data visibility=private` makes, then make the
  repository private on GitHub and run `just check-github` on `main`. The Actions policy for the
  rule-change check then no longer matters.

An update writes nothing into `crates/` apart from a published crate's `LICENSE` files, which it
adds or deletes as publishing or the license changes. So the answers that the crates' own files
hold need more than the update, and two can't change this way at all:

- **Name and kind.** An update records a new `project_name` or `kind` and rewrites the files
  outside `crates/` for it, but the crates keep their names and scaffold, so `just policy` fails,
  or passes on crates the new answer doesn't describe. To rename the project or change what it
  ships, generate a new project and move the code into it.
- **Description.** The update changes `CONTRIBUTING.md`. `README.md`, each crate's `description`
  in its `Cargo.toml` and its `//!` crate docs keep the old sentence; change the README in any
  pull request, and the crates in a code pull request.
- **License.** Between `MIT` and `MIT OR Apache-2.0`, the update replaces the root's license
  files. To change it
  to `none`, also remove `license.workspace = true` from every crate's `Cargo.toml`, in the
  update's pull request; Cargo can't load the workspace until each crate's line is gone.
  A crate's license line is a rule setting, so the pull request stays a rule change.
  It leaves `README.md` alone, so make its `## License` section match in the update's pull
  request. Under a license, `just policy` fails until the section links each of its files with a
  relative link.
- **Web UI.** The update doesn't add the app, so land it first, in a code pull request:
  `crates/blackbox/web` with a `package.json` that has `check` and `build` scripts, its
  `bun.lock` and its sources. Leave out its `tsconfig.json`, and any `.gitignore`, `bunfig.toml`
  or `.npmrc`, which are rules. In the app's directory, write the `bun.lock` with
  `bun install --save-text-lockfile --lockfile-only`, the command `just web-install` names when
  it's missing, and don't run a plain `bun install` or `just web-build` on that branch: until
  the update merges, `.gitignore` doesn't ignore the app's `node_modules/` and `dist/`, so
  `just rule-changes` counts what they write. Then run the update with `--data web_ui=true` and
  `--data 'other_interfaces=[service, web]'`, or, if the web UI becomes what a
  person sees first, with `--data interface=web` and
  `--data 'other_interfaces=[cli, service]'`. The update refuses
  `web_ui=true` without `web` among the interfaces.
  Add the app's settings files to its pull request. When the app trips a check that only a rule
  can settle, such as a class name `just typos` flags, which only an entry in `_typos.toml` lets
  through, land that rule in a rules pull request before the app's code pull request.
- **README.** An update never touches `README.md`, so when an answer changes what it says, such as
  the license, the visibility or a web UI, edit it in the update's pull request: its License
  section, its release badge and its Verify a release entry.

The other answers change only files the update writes.

## Update trellis

Renovate opens a pull request in its weekly run after trellis tags a new version. Before you merge
it, read that version's section in trellis's
[CHANGELOG.md](https://github.com/265866/trellis/blob/main/CHANGELOG.md): its "Action required in
projects" part says what to do before or after the update merges. To update by hand:

```sh
uvx copier update --defaults
```

An update never touches `crates/`, `Cargo.lock`, `CHANGELOG.md`, `docs/design.md` or `README.md`,
which are yours after the project is generated. A new project's README starts as an outline, and
one generated before trellis wrote outlines stays as it was.

An update can change `readme_sections` in `Cargo.toml`, which lists the README's `##` sections,
while the README keeps its own: `just policy` then fails until you rename or add the README's
sections to match, in the update's pull request. The version's CHANGELOG entry says when it does.

An update is a rule change, so it can't also change code. Copier merges the new template into
your edits to the files it renders, such as a crate's row in `CONTRIBUTING.md` and its settings in
`Cargo.toml` and `release-plz.toml`. Where trellis changed a line you changed, or one next to it,
Copier leaves conflict markers; resolve them before you commit. Once the update merges, run
`just check-github` on `main`. A newer trellis can set more than the one you set up with, so if it
reports a wrong setting, run `just setup-github`.

## Renew the release token

A fine-grained token expires on the date you set when you created it. In its last 14 days, the
release workflow's **Update the release PR** job warns on every run. Before it expires, create a
new one with the same access and replace the secret:

```sh
just set-release-token
```

Until you do, the **Update the release PR** job fails at its token check, which names what the
token lacks, and the release pull request stops updating.
