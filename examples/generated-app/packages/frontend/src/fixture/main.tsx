import { enableProbe, enableStateProbe, QueryProvider, statementTransport } from '@rayfin-migrate/kit';
import { createRoot } from 'react-dom/client';

import { requests } from '../queries/requests';
import { Workbook } from '../Workbook';
import { fixtureExecutor } from './executor';
import { liveExecutor } from './live';
// The clock reads what it read when the plan was made (the capture's time), so that every query is the
// planner's text for it: `./clock`, which the tests import too.
import './clock';

import '../global.css';

// Fixture mode: the workbook without sign-in or connector, every query answered from fixtures/, and
// the probe (`window.__rfmProbe`) on for the render gates. With `?data=live` (the gate harness's live
// mode) every query goes to the harness's validation endpoint instead. The state probe
// (`window.__rfmState`) lets gate G3 set the app's inputs and see what each sheet sent and drew.
enableProbe();
enableStateProbe();

const params = new URLSearchParams(window.location.search);
const live = params.get('data') === 'live';
const executor = live ? liveExecutor : fixtureExecutor;
// Each dashboard's queries go as its requests (`queries/requests.ts`), each statement answered on its own
// by the executor; `?requests=off` sends every query alone.
const together =
  params.get('requests') === 'off' ? undefined : { modules: requests, transport: statementTransport(executor) };
const root = document.getElementById('root');
if (root === null) throw new Error('fixture.html has no #root element');
createRoot(root).render(
  <QueryProvider executor={executor} requests={together}>
    <Workbook />
  </QueryProvider>,
);
