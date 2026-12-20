/**
 * Dashboard parameters. Each Tableau parameter becomes one typed field with its allowed values and
 * default; controls write it, queries read it through their slots.
 */

export const channelOptions = ['All channels', 'Online', 'Retail', 'Partner'] as const;

export type Channel = (typeof channelOptions)[number];

export interface DashboardParameters {
  readonly channel: Channel;
}

export const defaultParameters: DashboardParameters = { channel: 'All channels' };

/** The channel to filter on; the empty string means no filter. */
export function channelFilterValue(channel: Channel): string {
  return channel === 'All channels' ? '' : channel;
}

export function isChannel(value: string): value is Channel {
  return (channelOptions as readonly string[]).includes(value);
}
