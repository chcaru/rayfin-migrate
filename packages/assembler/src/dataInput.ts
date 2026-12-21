import type { OrderTerm, RegionalSettings } from '@rayfin-migrate/kit';
import type { FormControlProps, FormPermissions, FormWindow } from '@rayfin-migrate/kit/forms';
import type { AppAsset, AppIdentity, Diagnostic } from './input.js';

// The parts consumed from rfm_ir::data_app::DataAppInput.
export const DATA_APP_INPUT_VERSION = 2;

export interface DataAppInput {
  readonly version: number;
  readonly database: string;
  readonly app: AppIdentity;
  readonly regional: RegionalSettings;
  readonly entities?: readonly DataEntity[];
  readonly forms?: readonly DataForm[];
  readonly lists?: readonly DataList[];
  readonly navigation?: readonly { readonly slot: string; readonly steps?: readonly NavStep[] }[];
  readonly slots?: readonly DataSlot[];
  readonly residue?: readonly { readonly id: string; readonly code: string }[];
  readonly assets?: readonly AppAsset[];
  readonly diagnostics: readonly Diagnostic[];
}

export interface DataField {
  readonly name: string;
  readonly accessType: { readonly kind: string };
  readonly exact?: boolean;
}

export interface DataEntity {
  readonly id: string;
  readonly source: string;
  readonly sourceText?: string;
  readonly sourceOrder?: string;
  readonly key?: readonly string[];
  readonly fields?: readonly DataField[];
  readonly rowVersion?: string;
}

export interface DataForm {
  readonly id: string;
  readonly source: string;
  readonly component: string;
  readonly caption?: string;
  readonly view: { readonly kind: 'single' | 'continuous' | 'datasheet' | 'split' };
  readonly window: FormWindow;
  readonly permissions: FormPermissions;
  readonly recordSource?: {
    readonly read: string;
    readonly order?: readonly OrderTerm[];
    readonly filter?: DataFilter;
    readonly write?: { readonly entity: string };
  };
  readonly recordSelectors: boolean;
  readonly navigationButtons: boolean;
  readonly width: number;
  readonly sections?: readonly Section[];
  readonly controls?: readonly DataControl[];
}

export type SectionKind = 'header' | 'detail' | 'footer';

export interface Section {
  readonly kind: SectionKind;
  readonly height: number;
  readonly visible: boolean;
  readonly canGrow?: boolean;
  readonly back?: Color;
  readonly alternateBack?: Color;
}

export interface DataControl {
  readonly index: number;
  readonly name: string;
  readonly source: string;
  readonly domId: string;
  readonly section: SectionKind;
  readonly rect: { readonly left: number; readonly top: number; readonly width: number; readonly height: number };
  readonly anchor: NonNullable<FormControlProps['anchor']>;
  readonly parent?: number;
  readonly visible: boolean;
  readonly enabled: boolean;
  readonly locked?: boolean;
  readonly tab?: { readonly index: number };
  readonly tip?: string;
  readonly style: ControlStyle;
  readonly kind: ControlKind;
}

export type Color = { readonly kind: 'rgb'; readonly hex: string } | { readonly kind: 'theme' | 'system'; readonly index: number };

export interface ControlStyle {
  readonly font?: { readonly name: string; readonly size: number; readonly weight: number; readonly italic?: boolean; readonly underline?: boolean };
  readonly fore?: Color;
  readonly back?: Color;
  readonly transparent?: boolean;
  readonly border?: { readonly style: number; readonly width: number; readonly color?: Color };
  readonly margins?: { readonly top: number; readonly right: number; readonly bottom: number; readonly left: number };
  readonly align?: 'general' | 'left' | 'right' | 'center' | 'distribute';
  readonly effect?: string;
}

export type ControlKind =
  | { readonly kind: 'label'; readonly caption: string }
  | { readonly kind: 'textBox'; readonly binding: Binding; readonly display: Display; readonly column?: Column }
  | { readonly kind: 'comboBox'; readonly binding: Binding; readonly list: string; readonly column?: Column }
  | { readonly kind: 'commandButton'; readonly caption?: string; readonly picture?: string; readonly default?: boolean }
  | { readonly kind: 'image'; readonly picture: string; readonly sizeMode: 'clip' | 'stretch' | 'zoom'; readonly alignment: string }
  | { readonly kind: 'rectangle' }
  | { readonly kind: 'subform'; readonly source: Subform }
  | { readonly kind: 'optionGroup'; readonly binding: Binding; readonly default?: number }
  | { readonly kind: 'optionButton'; readonly value: number }
  | { readonly kind: 'residue'; readonly item: string };

export type Binding =
  | { readonly kind: 'field'; readonly name: string }
  | { readonly kind: 'unbound' }
  | { readonly kind: 'expression'; readonly text: string; readonly expr?: FormExpr };

export interface Display {
  readonly format?: string;
  readonly decimals?: number;
  readonly inputMask?: string;
  readonly richText?: boolean;
  readonly hyperlink?: boolean;
  readonly datePicker: boolean;
  readonly scrollBar?: boolean;
}

export interface Column {
  readonly order?: number;
  readonly tabIndex?: number;
  readonly width?: number;
  readonly hidden?: boolean;
  readonly caption?: string;
}

export type Literal =
  | { readonly kind: 'null' }
  | { readonly kind: 'text' | 'dateTime'; readonly value: string }
  | { readonly kind: 'boolean'; readonly value: boolean }
  | { readonly kind: 'number'; readonly decimal: string; readonly scale: number };

export type BinaryOp = 'concat' | 'add' | 'subtract' | 'multiply' | 'divide' | 'equal' | 'notEqual' | 'less'
  | 'lessOrEqual' | 'greater' | 'greaterOrEqual';

export type FormExpr =
  | { readonly kind: 'literal'; readonly value: Literal }
  | { readonly kind: 'field' | 'control'; readonly name: string }
  | { readonly kind: 'binary'; readonly op: BinaryOp; readonly left: FormExpr; readonly right: FormExpr }
  | { readonly kind: 'call'; readonly function: 'iif' | 'nz'; readonly args?: readonly FormExpr[] }
  | { readonly kind: 'aggregate'; readonly function: 'sum' | 'count'; readonly arg?: FormExpr };

export type Subform =
  | { readonly kind: 'linked'; readonly form: string; readonly master: readonly string[]; readonly child: readonly string[] }
  | { readonly kind: 'unlinked'; readonly form: string; readonly why: { readonly kind: 'showsAll' } | { readonly kind: 'filteredByQuery'; readonly filter: DataFilter } }
  | { readonly kind: 'empty'; readonly setBy?: readonly string[] };

export interface DataList {
  readonly id: string;
  readonly source:
    | { readonly kind: 'entity'; readonly entity: string; readonly order?: readonly OrderTerm[] }
    | { readonly kind: 'values'; readonly values?: readonly string[] };
  readonly columns: number;
  readonly boundColumn: number;
  readonly widths?: readonly number[];
  readonly limitToList?: boolean;
}

export interface DataFilter {
  readonly terms?: readonly { readonly field: string; readonly equals: ValueRef }[];
}

export type ValueRef =
  | { readonly kind: 'field'; readonly form: string; readonly field: string }
  | { readonly kind: 'control'; readonly form: string; readonly control: string; readonly through?: { readonly host: string; readonly control: string } };

interface ObjectRef {
  readonly objectType: 'form' | 'report';
  readonly name: string;
}

export type NavStep =
  | { readonly kind: 'openForm'; readonly form: string; readonly at?: { readonly key: string; readonly from: ValueRef };
      readonly dataMode: 'propertySettings' | 'edit' | 'readOnly' | 'add'; readonly window: 'normal' | 'dialog' }
  | { readonly kind: 'openReport'; readonly report: string; readonly view: string }
  | { readonly kind: 'close'; readonly object?: ObjectRef }
  | { readonly kind: 'goToRecord'; readonly object?: ObjectRef; readonly to:
      | { readonly kind: 'first' | 'last' | 'new' }
      | { readonly kind: 'previous' | 'next'; readonly by: number }
      | { readonly kind: 'goTo'; readonly record: number } };

export interface DataSlot {
  readonly id: string;
  readonly form: string;
  readonly control?: string;
  readonly event: string;
}

export function parseDataAppInput(text: string): DataAppInput {
  const value = JSON.parse(text) as unknown;
  if (value === null || typeof value !== 'object' || !('version' in value) || value.version !== DATA_APP_INPUT_VERSION
    || !('database' in value) || typeof value.database !== 'string' || !('app' in value) || !('regional' in value)
    || !('diagnostics' in value) || !Array.isArray(value.diagnostics)) {
    throw new Error(`Expected data app input version ${DATA_APP_INPUT_VERSION}`);
  }
  return value as DataAppInput;
}
