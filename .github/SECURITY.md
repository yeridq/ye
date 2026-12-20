# Reporting a security issue

Use **Security → Report a vulnerability** in the Ye source repository to [send a private report](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/report-privately). If that option is unavailable, open an issue titled “Private security contact requested” with no technical details. Wait for a private channel before sharing the report.

Include the Ye version, Windows version, installation method, affected command, expected behavior and actual impact. Use a minimal reproduction with invented paths and data. Mention whether the issue affects a portable copy, managed install, agent integration or release package.

Keep credentials, private keys, session data and unredacted output out of issues and pull requests. If a credential was exposed, revoke it with its provider. See [privacy controls](../docs/PRIVACY.md) for local storage and cleanup.

For installation or update issues, include the release tag and file hash if available. Keep any suspect executable private.
