import { act, useState, type ReactElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { Dashboard, Zone } from './layout.js';
import { NavigationButton, ShowHideButton, dashboardHref, useDashboardRoute } from './navigation.js';
import { disableProbe, enableProbe, snapshot, type ProbeButtonContent } from './probe.js';

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  window.location.hash = '';
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  enableProbe();
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  disableProbe();
});

function show(element: ReactElement): void {
  act(() => root.render(element));
}

function buttons(): [string, ProbeButtonContent][] {
  return snapshot().components.flatMap((c) => (c.kind === 'button' ? [[c.id, c.content] as [string, ProbeButtonContent]] : []));
}

function Workbook(): ReactElement {
  const shown = useDashboardRoute(['overview', 'details']);
  return shown === 'details' ? (
    <Dashboard id="details" width={400} height={300}>
      <Zone id="back" rect={[0, 0, 100, 30]}>
        <NavigationButton id="back" to="overview" caption="Back" />
      </Zone>
    </Dashboard>
  ) : (
    <Dashboard id="overview" width={400} height={300}>
      <Zone id="to-details" rect={[0, 0, 100, 30]}>
        <NavigationButton id="to-details" to="details" caption="Details" style={{ bold: true, fontSize: 12 }} tooltip="Open the details" />
      </Zone>
    </Dashboard>
  );
}

async function hashChange(hash: string): Promise<void> {
  await act(async () => {
    window.location.hash = hash;
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await Promise.resolve();
  });
}

describe('dashboard routing and navigation buttons', () => {
  it('shows the dashboard the hash names, and the first one otherwise', async () => {
    show(<Workbook />);
    expect(host.querySelector('[data-rfm-dashboard]')?.getAttribute('data-rfm-dashboard')).toBe('overview');
    await hashChange(dashboardHref('details'));
    expect(host.querySelector('[data-rfm-dashboard]')?.getAttribute('data-rfm-dashboard')).toBe('details');
    await hashChange('#nowhere');
    expect(host.querySelector('[data-rfm-dashboard]')?.getAttribute('data-rfm-dashboard')).toBe('overview');
  });

  it('links a navigation button to its dashboard, and the probe reports the link as drawn', async () => {
    show(<Workbook />);
    const link = host.querySelector<HTMLAnchorElement>('[data-rfm-button="to-details"]');
    expect([link?.getAttribute('href'), link?.title, link?.textContent]).toEqual(['#details', 'Open the details', 'Details']);
    expect(buttons()).toEqual([
      [
        'to-details',
        {
          action: 'navigate',
          target: 'details',
          shown: null,
          caption: 'Details',
          image: null,
          tooltip: 'Open the details',
        },
      ],
    ]);
    link?.setAttribute('href', '#elsewhere');
    expect(buttons()[0]?.[1].target).toBe('elsewhere');
    await hashChange('#details');
    expect(buttons()).toEqual([
      [
        'back',
        {
          action: 'navigate',
          target: 'overview',
          shown: null,
          caption: 'Back',
          image: null,
          tooltip: null,
        },
      ],
    ]);
  });

  it('fills its zone and draws the caption in its style', () => {
    show(<Workbook />);
    const link = host.querySelector<HTMLAnchorElement>('[data-rfm-button="to-details"]');
    expect([link?.style.width, link?.style.height]).toEqual(['100px', '30px']);
    const caption = link?.querySelector('span');
    expect([caption?.style.fontWeight, caption?.style.fontSize, caption?.style.color]).toEqual(['bold', '16px', 'rgb(51, 51, 51)']);
  });
});

function Panel(): ReactElement {
  const [notesShown, setNotesShown] = useState(false);
  return (
    <Dashboard id="overview" width={400} height={300}>
      <Zone id="toggle" rect={[0, 0, 30, 30]}>
        <ShowHideButton id="toggle" shown={notesShown} onToggle={setNotesShown} whenHidden={{ image: 'info.png', tooltip: 'Notes' }} />
      </Zone>
      {notesShown && <Zone id="notes" rect={[40, 0, 200, 100]} />}
    </Dashboard>
  );
}

describe('show/hide buttons', () => {
  it('shows and hides the zones it toggles, and the probe reports the state and face', () => {
    show(<Panel />);
    const button = host.querySelector<HTMLButtonElement>('[data-rfm-button="toggle"]');
    expect(host.querySelector('[data-rfm-zone="notes"]')).toBeNull();
    expect(buttons()).toEqual([
      [
        'toggle',
        {
          action: 'toggle',
          target: null,
          shown: false,
          caption: null,
          image: 'info.png',
          tooltip: 'Notes',
        },
      ],
    ]);
    act(() => button?.click());
    expect(host.querySelector('[data-rfm-zone="notes"]')).not.toBeNull();
    expect(button?.getAttribute('aria-pressed')).toBe('true');
    expect(button?.textContent).toBe('×');
    expect(buttons()[0]?.[1]).toMatchObject({ shown: true, image: null });
    act(() => button?.click());
    expect(host.querySelector('[data-rfm-zone="notes"]')).toBeNull();
  });
});
