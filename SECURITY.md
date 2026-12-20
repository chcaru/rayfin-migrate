# Security

## Reporting a vulnerability

Report it privately, through GitHub's private vulnerability reporting on this repository: the
"Security" tab, then "Report a vulnerability". Do not open a public issue, and do not put the
details in a pull request.

Say what is affected (the command, the file or the generated app's part), how to reproduce it
with a workbook you are free to share or a synthetic one, and what an attacker gains. Do not send
data from a workbook that is not yours to publish.

## Scope

In scope:

- the tool: the `rayfin-migrate` command line, the repository's `xtask` commands and the
  notebooks and queries it sends to Microsoft Fabric;
- the generated apps' templates and the component library (`packages/kit`), as the tool writes
  them into an app.

Not in scope:

- a workbook's own data, and what a workbook's author put in it;
- an app after someone has changed it by hand;
- Microsoft Fabric, Tableau and the other products the tool reads or targets: report those to
  their owners.

## What to expect

This is a personal project of its author, not a product. There is no service-level promise:
a report is read and answered as soon as it can be, and a fix is credited in
[CHANGELOG.md](CHANGELOG.md) with your agreement.
