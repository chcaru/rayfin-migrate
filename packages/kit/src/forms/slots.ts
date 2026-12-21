export type SlotHandlers<Context, Slot extends string> = Readonly<Partial<Record<Slot, (context: Context) => unknown>>>;

export interface DefinedSlots<Context, Slot extends string> {
  readonly form: string;
  readonly handlers: SlotHandlers<Context, Slot>;
}

/** Describe handlers without invoking them. */
export function defineSlots<Context, Slot extends string>(
  form: string,
  handlers: SlotHandlers<Context, Slot>,
): DefinedSlots<Context, Slot> {
  return Object.freeze({ form, handlers: Object.freeze({ ...handlers }) });
}
