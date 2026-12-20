import type { ReactElement } from 'react';

export interface UnsupportedProps {
  readonly id: string;
  /** What the workbook shows here. */
  readonly label: string;
  /** Why the app does not draw it yet. */
  readonly reasons?: readonly string[];
}

/** A clearly marked stand-in for a part of the workbook the app does not draw yet. */
export function Unsupported({ id, label, reasons = [] }: UnsupportedProps): ReactElement {
  return (
    <div
      role="note"
      data-rfm-unsupported={id}
      className="flex h-full w-full flex-col justify-center gap-1 overflow-hidden border border-dashed border-muted-foreground p-2 text-xs text-muted-foreground"
    >
      <span className="font-medium">Not migrated: {label}</span>
      {reasons.map((reason) => (
        <span key={reason}>{reason}</span>
      ))}
    </div>
  );
}
