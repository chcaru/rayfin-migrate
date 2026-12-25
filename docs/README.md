# Documentation

Start with [../README.md](../README.md) (what the tool is, its measured status, a quick start).

## Using the tool

Read these in order. Each is short enough to read whole.

| Document | What it is for |
|---|---|
| [user/getting-started.md](user/getting-started.md) | Prerequisites, build, the offline path on your own workbooks, the census of a folder, one run end to end on Microsoft Fabric, the batch run |
| [user/reading-results.md](user/reading-results.md) | How to read a plan, a scorecard, the census report and the portfolio page; the terms "ready", "planned", "complete app", "wholly migrated"; why a workbook can read "failed" while its numbers are right |
| [user/blockers.md](user/blockers.md) | Every blocker and omission name you will meet, what it means in Tableau terms, and what to do about it |
| [user/after-migration.md](user/after-migration.md) | The shape of a generated app, how to change it, the fleet repository and its catalog, what regeneration does to hand edits |
| [user/limits.md](user/limits.md) | What the tool does not do yet, what is not verified, and the platform limits a user meets |
| [user/plan.md](user/plan.md) | What is planned next, the path to "wholly migrated" and why it is not a forecast, and what helps: your census report |
| [user/reporting.md](user/reporting.md) | How to report a finding usefully, without sharing workbook content |

## Contributing

| Document | What it is for |
|---|---|
| [../CONTRIBUTING.md](../CONTRIBUTING.md) | How a contribution is judged (evidence of what the source does), working with AI agents, the checks, how a pull request lands |
| [sources/README.md](sources/README.md) | Adding a source: what a source is, what the tool gives one and what is not general yet, what it must bring, the stages and what proves each, where the code goes, fixtures and samples, how its pull requests are judged |
| [backlog.md](backlog.md) | What is left to do, ranked by what each item frees, with good first contributions |
| [../SECURITY.md](../SECURITY.md) | How to report a vulnerability privately, and what is in scope |

## Design records

These are the records of how the tool was designed and built, written for the people developing
it. Each says which parts are measured and which are design. The current status is in the README,
not here; a figure in a record is the figure at the time it was written.

| Document | What it is for |
|---|---|
| [architecture.md](architecture.md) | The design: purpose and thesis, design decisions D1 to D15, the pipeline, the intermediate representation, data staging and the semantic model, calculations and queries, visuals, the generated app and its component library, deployment, fleet repos and the catalog, reuse |
| [alternatives.md](alternatives.md) | Design alternatives that were considered and rejected, why, and what was chosen instead |
| [sources/tableau.md](sources/tableau.md) | Tableau workbooks as a source: where each of its parts lives |
| [sources/power-bi.md](sources/power-bi.md) | Power BI reports: offline inventory and assembly input, report scorecards, and the Windows-only comparison of one invented project |
| [sources/access.md](sources/access.md) | Microsoft Access databases as a source, the first data application, in progress: the plan, slice by slice, with what was measured for it |
| [validation.md](validation.md) | How a migrated report is checked against Tableau: the oracle, gates G0 to G6, the scenario plan, the scorecard, and what "accepted" means |
| [interaction.md](interaction.md) | Parameters, the clock and filter controls: the query module per worksheet, the app's answer to a change of state, and gate G3 |
| [performance.md](performance.md) | The speed target, where the time goes, the levers, the approved query forms, and how speed is enforced |
| [repair-and-learning.md](repair-and-learning.md) | The bounded repair agent for leftover failures, fixes as commits, and how recurring fixes and shapes are promoted (design) |
| [roadmap.md](roadmap.md) | The sources and what supporting one means; for the Tableau source, the phases, what each delivered, and the open risks and questions |
| [evidence.md](evidence.md) | The census of the 8 sample workbooks and a summary of the experiments behind the design |
| [spikes/](spikes/README.md) | Engineering records of the work, published one at a time; the index lists those published |

Design decisions are referred to by ID (D1, D2, ...), gates by G0 to G6 and experiments by E1,
E2, ...; these IDs are stable and appear in code and in the scorecard.
