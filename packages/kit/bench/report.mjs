// Prints the fidelity diffs from bench/.out/results-*.json: `node bench/report.mjs [file] [profile] [id]`.
import { readFileSync } from 'node:fs';

const [file = 'bench/.out/results-fidelity.json', profile = 'faithful', id] = process.argv.slice(2);
const r = JSON.parse(readFileSync(file, 'utf8'));
for (const x of r.fidelity) {
  if (profile !== '*' && x.profile !== profile) continue;
  if (id && x.id !== id) continue;
  const kinds = {};
  for (const d of x.diffs) kinds[d.kind] = (kinds[d.kind] ?? 0) + 1;
  console.log(`== ${x.profile} ${x.id} ${JSON.stringify(x.size)} ${x.error ?? ''} svg ${x.svg?.join(' -> ')} ${JSON.stringify(kinds)}`);
  if (id || profile === 'faithful') for (const d of x.diffs) console.log(`   ${d.kind} ${d.key} :: ${d.detail.slice(0, 260)}`);
}
