# Security policy

## Supported versions

Gitaverse has no releases yet. Only the `main` branch is supported, and security fixes land there. To get them, update your clone with `make update` ([installing.md](docs/documentation/installing.md)).

## Reporting a vulnerability

Report security problems privately, through GitHub's private vulnerability reporting: open the repository's **Security** tab and choose **Report a vulnerability**. Never report them in a public issue, pull request or discussion.

Include what you can of:

- what the problem is, and what an attacker could do with it;
- the steps to reproduce it, or a proof of concept;
- the commit you tested (`git rev-parse --short HEAD` in your clone), your operating system and your git version.

The report stays private between you and the maintainers while the fix is prepared. When the fix is on `main`, a security advisory describes the problem and credits you, unless you would rather not be named.

## What is sensitive in Gitaverse

Gitaverse is a desktop app that runs your git and handles your credentials. These parts need the most care, and reports about them are especially welcome:

- **Git credentials and askpass.** Every git operation runs through the git you have installed. When git or ssh asks for a user name, a password, a passphrase or a host key, `GIT_ASKPASS` and `SSH_ASKPASS` point at Gitaverse's own helper. The helper passes the prompt to the app over a local socket, and the app asks you in a dialog; an answer can be remembered for the session. Credentials are stored through `git credential`, in the credential helper you configured.
- **The OS keychain.** The Anthropic API key for Analyse with Claude comes from the `ANTHROPIC_API_KEY` environment variable or from the keychain: the macOS Keychain, or the Secret Service (GNOME Keyring, KWallet) on Linux. Without a keychain the key is not stored at all, and never in a plain file.
- **OAuth tokens.** Hosting accounts (GitHub, GitLab, Bitbucket, Azure DevOps, Gitea) sign in with OAuth, through the system browser and a redirect to a listener on the loopback interface or the device flow, or with a personal access token. Tokens are stored through `git credential`, and a token must only ever go to its own host. In the app, hosting accounts still work only in the demo repository; the headless core already has them.
- **SSH and signing keys.** The profile editor chooses the SSH key and the signing key your commits use, reads the key files to check them, and writes the choice to your git configuration. The core can also create keys with `ssh-keygen`. Private keys stay on your computer: git, ssh and gpg use them there.
- **Analyse with Claude.** It sends the change you choose to Anthropic, through your Claude Code login or your API key: the diff, the commit message and file paths, the signatures of the changed code, and short lines from other files that use it. Nothing is sent until you press **Analyse**, and binary, ignored, secret-looking and submodule files are never sent ([Privacy](README.md#privacy)). A way to make it send more than that is a vulnerability.

A problem in git itself, in your credential helper or in one of the libraries Gitaverse uses belongs to that project. If it affects Gitaverse in a way Gitaverse could prevent, report it here too.
