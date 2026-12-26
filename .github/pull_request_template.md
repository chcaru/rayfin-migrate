<!--
Read CONTRIBUTING.md first. Keep the headings: the evidence check reads them.
A change to Markdown files or docs/ alone is not checked. Code under crates/ or packages/ needs
both lines "Frees:" and "Loses:" filled in.
Use full URLs for links in the description.
-->

## What and why

<!-- What this changes, and the backlog item or issue it addresses. -->

## Evidence

- Frees: <!-- by count, before → after, on the source's census or samples. For Tableau: worksheets planned, checks passing. For a source in progress: what it accounts for or proves (docs/sources/README.md, "How its pull requests are judged") -->
- Loses: <!-- what was right before and is wrong or refused after, in this source and in every other; "nothing", with how you checked -->

<!-- How it was shown: the census, the samples, a capture of the source's own output, a file made
for the purpose. For a change that makes the tool refuse something, the count measured before.
CI proves what reads a source's files or its portable export, on synthetic fixtures. What needs a
service or the source's own engine (a capture, an exporter, an oracle) is run on a machine that
has it: give the command, the counts and the engine's version. -->

## Checklist

- [ ] A test fails without this change (synthetic fixture, no third-party data).
- [ ] The checks pass locally (CONTRIBUTING.md, "Run the checks locally").
- [ ] `CHANGELOG.md` has an entry if a result can change for someone who reruns a workbook or another source's file.
- [ ] `fingerprint::VOCABULARY` and the kit's surface are updated if this changes them (AGENTS.md, section 2).
- [ ] For a change that alters the query text of any worksheet, the numbered table of CONTRIBUTING.md item 5 is attached as a comment (with a count of zero if empty), with every worksheet judged or, where item 5 allows it, listed as not judged; for a change to how marks are drawn, the summary line of item 6's fixture comparison is quoted in Evidence.
- [ ] Nothing from a file of a source that is not mine to publish: no data, names, formulas, query or code text, or screenshots. (One exception: CONTRIBUTING.md, "Never commit".)

## Authorship

Agent used: <!-- none / which agent, and what a person checked -->
