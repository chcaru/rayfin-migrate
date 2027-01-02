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
  // Reasons that outgrow the box begin at its top and scroll. They may reach its border before they do, so
  // there is no padding above and below them; the least height keeps one line in a zone lower than that.
  const fit =
    reasons.length > 0
      ? 'min-h-4.5 justify-center-safe overflow-x-hidden overflow-y-auto px-2 wrap-break-word'
      : 'justify-center overflow-hidden p-2';
  return (
    <div
      role="note"
      data-rfm-unsupported={id}
      className={`flex h-full w-full flex-col gap-1 border border-dashed border-muted-foreground text-xs text-muted-foreground ${fit}`}
    >
      <span className="font-medium">Not migrated: {label}</span>
      {reasons.map((reason) => (
        <span key={reason}>{reason}</span>
      ))}
    </div>
  );
}
