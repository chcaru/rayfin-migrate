import type { ChangeEvent, ReactElement } from 'react';

/**
 * A select control bound to one parameter. Local stand-in for the kit's parameter control; the
 * assembler will emit the kit component once it exists.
 */
export interface ParameterSelectProps<T extends string> {
  readonly id: string;
  readonly label: string;
  readonly options: readonly T[];
  readonly value: T;
  readonly isOption: (value: string) => value is T;
  readonly onChange: (value: T) => void;
}

export function ParameterSelect<T extends string>({
  id,
  label,
  options,
  value,
  isOption,
  onChange,
}: ParameterSelectProps<T>): ReactElement {
  const handleChange = (event: ChangeEvent<HTMLSelectElement>): void => {
    if (isOption(event.target.value)) onChange(event.target.value);
  };
  return (
    <label className="flex h-full items-center gap-2 text-sm" htmlFor={id}>
      <span className="whitespace-nowrap text-muted-foreground">{label}</span>
      <select
        id={id}
        className="h-full min-w-0 flex-1 rounded border border-border bg-background px-2"
        value={value}
        onChange={handleChange}
      >
        {options.map((option) => (
          <option key={option} value={option}>
            {option}
          </option>
        ))}
      </select>
    </label>
  );
}
