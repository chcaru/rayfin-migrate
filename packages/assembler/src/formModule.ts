import { attr, Imports, literal, str } from './code.js';
import type { Binding, Color, DataAppInput, DataControl, DataForm, Display, FormExpr, SectionKind } from './dataInput.js';

const KIT = '@rayfin-migrate/kit';
const FORMS = `${KIT}/forms`;
const VALUES = './form-values';
const RUNTIME = './form-runtime';

function usesRow(expr: FormExpr): boolean {
  switch (expr.kind) {
    case 'field':
    case 'control': return true;
    case 'binary': return usesRow(expr.left) || usesRow(expr.right);
    case 'call': return expr.args?.some(usesRow) ?? false;
    default: return false;
  }
}

function rgb(color: Color | undefined): string | undefined {
  if (color?.kind === 'rgb' && /^#[0-9a-f]{6}$/iu.test(color.hex)) return color.hex;
  if (color?.kind === 'system') {
    return new Map([[5, 'Canvas'], [8, 'CanvasText'], [13, 'Highlight'], [14, 'HighlightText'], [15, 'ButtonFace'], [18, 'ButtonText']]).get(color.index);
  }
  return undefined;
}

function style(control: DataControl): Record<string, string | number | undefined> {
  const { font, fore, back, transparent, border, margins, align } = control.style;
  const borders = ['none', 'solid', 'dashed', 'dashed', 'dotted', 'dashed', 'dotted', 'dashed', 'double'];
  return {
    fontFamily: font?.name,
    fontSize: font ? `${font.size}pt` : undefined,
    fontWeight: font?.weight,
    fontStyle: font?.italic ? 'italic' : undefined,
    textDecoration: font?.underline ? 'underline' : undefined,
    color: rgb(fore),
    backgroundColor: transparent ? 'transparent' : rgb(back),
    borderStyle: border === undefined ? undefined : borders[border.style],
    borderWidth: border === undefined ? undefined : Math.max(1, border.width),
    borderColor: rgb(border?.color),
    padding: margins ? [margins.top, margins.right, margins.bottom, margins.left].map((v) => `${v / 15}px`).join(' ') : undefined,
    textAlign: align === 'general' ? undefined : align === 'distribute' ? 'justify' : align,
  };
}

function attributes(values: Readonly<Record<string, string | number | boolean | undefined>>): string {
  return Object.entries(values).map(([key, value]) => attr(key, value)).join('');
}

function primitive(kind: 'number' | 'boolean' | 'string', value: unknown, path: string): string {
  if (kind === 'number' && typeof value === 'number' && Number.isFinite(value)) return String(value);
  if (kind === 'boolean' && typeof value === 'boolean') return String(value);
  if (kind === 'string' && typeof value === 'string') return str(value);
  throw new Error(`${path}: expected a ${kind === 'number' ? 'finite number' : kind}`);
}

function identifierSuffix(value: unknown, path: string): string {
  const suffix = primitive('number', value, path);
  if (!/^\d+$/u.test(suffix)) throw new Error(`${path}: expected a nonnegative integer`);
  return suffix;
}

export function formModule(input: DataAppInput, form: DataForm): string {
  const imports = new Imports();
  imports.type('react', 'ReactElement');
  imports.type(RUNTIME, 'FormProps');
  imports.value(RUNTIME, 'useDisplayedForm');
  imports.value(FORMS, 'FormPage');
  imports.type(FORMS, 'FormDef');
  const sections = form.sections ?? [];
  const controls = form.controls ?? [];
  const formPath = `forms[${input.forms?.indexOf(form) ?? -1}]`;
  const controlPath = (control: DataControl) => `${formPath}.controls[${controls.indexOf(control)}]`;
  const source = form.recordSource;
  const entity = input.entities?.find(({ id }) => id === source?.read);
  if (source && !entity) throw new Error(`${form.id}: unknown record source`);
  if (entity) imports.value('./entities', 'entities');
  const totals = new Map<string, { fn: 'sum' | 'count'; field?: string }>();
  const helpers: string[] = [];

  function expression(expr: FormExpr, row: string): string {
    switch (expr.kind) {
      case 'literal':
        imports.value(VALUES, 'cell');
        return `cell(${literal(expr.value)})`;
      case 'field':
        imports.value(VALUES, 'field');
        return `field(${row}, ${str(expr.name)})`;
      case 'control':
        return `(values[${str(expr.name)}]?.(${row}) ?? null)`;
      case 'binary':
        imports.value(VALUES, 'binary');
        imports.value('./entities', 'regional');
        return `binary(${str(expr.op)}, ${expression(expr.left, row)}, ${expression(expr.right, row)}, regional)`;
      case 'call': {
        const args = expr.args ?? [];
        const [first, second, third] = args;
        if (expr.function === 'nz' && first && args.length <= 2) {
          return `(${expression(first, row)} ?? ${second ? expression(second, row) : "''"})`;
        }
        if (expr.function === 'iif' && first && second && third && args.length === 3) {
          imports.value(VALUES, 'truth');
          return `(truth(${expression(first, row)}) ? ${expression(second, row)} : ${expression(third, row)})`;
        }
        throw new Error(`${form.id}: invalid form function`);
      }
      case 'aggregate': {
        if (expr.arg && expr.arg.kind !== 'field') throw new Error(`${form.id}: aggregate has no named field`);
        const query = { fn: expr.function, ...(expr.arg ? { field: expr.arg.name } : {}) };
        const key = JSON.stringify(query);
        const prior = [...totals.keys()].indexOf(key);
        const index = prior < 0 ? totals.size : prior;
        if (prior < 0) totals.set(key, query);
        return `(totals.values[${index}] ?? null)`;
      }
    }
  }

  function bindingValue(binding: Binding): string {
    switch (binding.kind) {
      case 'unbound': return 'null';
      case 'field':
        imports.value(VALUES, 'field');
        return `field(row, ${str(binding.name)})`;
      case 'expression':
        return binding.expr ? expression(binding.expr, 'row') : 'null';
    }
  }

  const values = controls.map((control) => {
    const kind = control.kind;
    const binding = 'binding' in kind ? kind.binding : undefined;
    const value = kind.kind === 'optionGroup' && binding?.kind === 'unbound' ? literal(kind.default)
      : binding ? bindingValue(binding)
      : kind.kind === 'optionButton' ? literal(kind.value)
        : kind.kind === 'label' ? str(kind.caption) : 'null';
    const parameter = binding?.kind === 'field' || (binding?.kind === 'expression' && binding.expr && usesRow(binding.expr)) ? 'row' : '';
    return `[${str(control.name)}]: (${parameter}) => ${value}`;
  });
  if (values.length > 0) {
    imports.type(KIT, 'FieldValue');
    imports.type(KIT, 'RecordRow');
  }

  function formatter(control: DataControl, binding: Binding, display: Display): string | undefined {
    const type = binding.kind === 'field' ? entity?.fields?.find(({ name }) => name === binding.name)?.accessType.kind : undefined;
    const pattern = display.format ?? (type === 'currency' ? 'Currency'
      : type === 'dateTime' || type === 'dateTimeExtended' ? 'General Date'
        : type === 'yesNo' ? 'Yes/No'
          : ['single', 'double', 'decimal'].includes(type ?? '') || display.decimals !== undefined ? 'General Number' : undefined);
    if (pattern === undefined) return undefined;
    imports.value(KIT, 'accessFormat');
    imports.value('./entities', 'regional');
    const path = controlPath(control);
    const name = `format${identifierSuffix(control.index, `${path}.index`)}`;
    const options = display.decimals === undefined
      ? '' : `, { decimalPlaces: ${primitive('number', display.decimals, `${path}.display.decimals`)} }`;
    helpers.push(`const ${name} = accessFormat(${primitive('string', pattern, `${path}.display.format`)}, regional${options});`);
    return name;
  }

  function boundProps(control: DataControl, binding: Binding): string {
    return binding.kind === 'field' ? attr('field', binding.name)
      : binding.kind === 'expression' ? ` value={(row) => values[${str(control.name)}]?.(row) ?? null}` : '';
  }

  function navigation(control: DataControl, row = false): string | undefined {
    const slot = input.slots?.find((candidate) => candidate.form === form.id && candidate.event === 'OnClick' && candidate.control === control.name);
    const steps = input.navigation?.find((candidate) => candidate.slot === slot?.id)?.steps;
    return steps?.length ? `(${row ? 'row' : ''}) => form.navigate(${literal(steps)}${row ? ', row' : ''})` : undefined;
  }

  const columnSpecs: string[] = [];
  function renderControl(control: DataControl, parent?: DataControl): string {
    const { kind, rect } = control;
    const path = controlPath(control);
    const width = primitive('number', rect.width, `${path}.rect.width`);
    const height = primitive('number', rect.height, `${path}.rect.height`);
    const placement = [
      primitive('number', rect.left - (parent?.rect.left ?? 0), `${path}.rect.left`),
      primitive('number', rect.top - (parent?.rect.top ?? 0), `${path}.rect.top`),
      width, height,
    ];
    const css = style(control);
    const appearance = Object.values(css).some((value) => value !== undefined) ? ` style={${literal(css)}}` : '';
    const shared = attributes({
      id: control.domId, visible: control.visible, enabled: control.enabled, locked: control.locked,
      tabIndex: control.tab?.index, tabStop: control.tab !== undefined, tip: control.tip,
    }) + ` rect={[${placement.join(', ')}]} anchor={${literal(control.anchor)}}${appearance}`;
    function tag(name: string, props = '', children?: string): string {
      imports.value(FORMS, name);
      return children ? `<${name}${shared}${props}>${children}</${name}>` : `<${name}${shared}${props} />`;
    }
    switch (kind.kind) {
      case 'label':
        return tag('FormLabel', attributes({ caption: kind.caption, for: controls.find((other) => other.index === control.parent)?.domId }));
      case 'textBox': {
        const format = formatter(control, kind.binding, kind.display);
        const { decimals, datePicker, inputMask, scrollBar, richText, hyperlink } = kind.display;
        return tag('FormTextBox', boundProps(control, kind.binding)
          + attributes({ decimals, datePicker, mask: inputMask, scrollBar, richText, hyperlink })
          + attr('format', format, true) + attr('onClick', navigation(control), true));
      }
      case 'comboBox':
        imports.value('./lists', 'lists');
        return tag('FormComboBox', boundProps(control, kind.binding) + ` list={lists[${str(kind.list)}]} readers={form.readers}`);
      case 'commandButton':
        return tag('FormButton', attributes({ caption: kind.caption, isDefault: kind.default })
          + (kind.picture ? ` picture={import.meta.env.BASE_URL + ${str(kind.picture)}}` : '') + attr('onClick', navigation(control), true));
      case 'image':
        return tag('FormImage', ` src={import.meta.env.BASE_URL + ${str(kind.picture)}}` + attributes({ sizeMode: kind.sizeMode, alignment: kind.alignment }));
      case 'rectangle':
        return tag('FormRectangle');
      case 'subform': {
        const child = kind.source;
        if (child.kind === 'empty') return tag('FormSubform');
        const link = child.kind === 'linked' ? `link${identifierSuffix(control.index, `${path}.index`)}` : undefined;
        if (link && child.kind === 'linked') helpers.push(`const ${link} = ${literal({ master: child.master, child: child.child })} as const;`);
        const formId = primitive('string', child.form, `${path}.kind.source.form`);
        const name = primitive('string', control.name, `${path}.name`);
        return tag('FormSubform', attr('link', link, true)
          + ` form={(open) => form.subform(${formId}, ${name}, open, ${width}, ${height})}`);
      }
      case 'optionGroup': {
        const options = controls.filter((other) => other.parent === control.index && other.kind.kind === 'optionButton');
        return tag('FormOptionGroup', boundProps(control, kind.binding) + attr('default', kind.default), options.map((option) => renderControl(option, control)).join('\n'));
      }
      case 'optionButton':
        return tag('FormOptionButton', attr('value', kind.value));
      case 'residue': {
        const item = input.residue?.find(({ id }) => id === kind.item);
        if (!item) throw new Error(`${form.id}: missing residue item`);
        return tag('FormResidue', attributes({ item: item.id, code: item.code }));
      }
      default:
        throw new Error(`${form.id}: unsupported form control`);
    }
  }

  function section(kind: SectionKind): string {
    const section = sections.find((entry) => entry.kind === kind);
    if (!section) return '';
    const shown = controls.filter((control) => control.section === kind && !(control.parent !== undefined && control.kind.kind === 'optionButton'));
    const children = shown.map((control) => renderControl(control)).join('\n');
    const props = attributes({
      kind, height: section.height, visible: section.visible, canGrow: section.canGrow,
      background: rgb(section.back), alternateBackground: rgb(section.alternateBack),
    });
    imports.value(FORMS, 'FormSection');
    return ` ${kind}={<FormSection${props}>${children}</FormSection>}`;
  }

  let display: string;
  if (form.view.kind === 'datasheet') {
    imports.value(FORMS, 'FormDatasheet');
    for (const control of controls) {
      const kind = control.kind;
      if (control.section !== 'detail' || (kind.kind !== 'textBox' && kind.kind !== 'comboBox')) continue;
      const label = controls.find((candidate) => candidate.parent === control.index && candidate.kind.kind === 'label')?.kind;
      const field = kind.binding.kind === 'field' ? kind.binding.name : undefined;
      const props = {
        id: control.domId,
        kind: kind.kind,
        field,
        order: kind.column?.order,
        hidden: kind.column?.hidden,
        caption: kind.column?.caption ?? (label?.kind === 'label' ? label.caption : undefined) ?? field ?? control.name,
        width: kind.column?.width,
        defaultWidth: control.rect.width,
        tabIndex: kind.column?.tabIndex ?? control.tab?.index,
        tabStop: control.tab !== undefined,
        decimals: kind.kind === 'textBox' ? kind.display.decimals : undefined,
        richText: kind.kind === 'textBox' && kind.display.richText ? true : undefined,
        enabled: control.enabled,
        locked: control.locked,
        style: style(control),
      };
      const format = kind.kind === 'textBox' ? formatter(control, kind.binding, kind.display) : undefined;
      const onClick = navigation(control, true);
      if (kind.kind === 'comboBox') imports.value('./lists', 'lists');
      columnSpecs.push(`{ ...${literal(props)}${format ? `, format: ${format}` : ''}${onClick ? `, onClick: ${onClick}` : ''}`
        + (kind.kind === 'comboBox' ? `, list: lists[${str(kind.list)}]` : '')
        + (kind.binding.kind === 'expression' ? `, value: (row) => values[${str(control.name)}]?.(row) ?? null` : '') + ' }');
    }
    const detail = sections.find(({ kind }) => kind === 'detail');
    const height = detail ? primitive('number', detail.height, `${formPath}.sections[${sections.indexOf(detail)}].height`) : '0';
    const width = primitive('number', form.width, `${formPath}.width`);
    const recordSelectors = primitive('boolean', form.recordSelectors, `${formPath}.recordSelectors`);
    display = ` datasheet={<FormDatasheet store={form.store} readers={form.readers} width={props.insideWidth ?? ${width}}
      height={props.insideHeight ?? ${height}} recordSelectors={${recordSelectors}} columns={[${columnSpecs.join(',\n')}]} />}`;
  } else {
    display = section('header') + section('detail') + section('footer');
  }
  const dimensions = (['header', 'detail', 'footer'] as const).map((kind) => {
    const part = sections.find((entry) => entry.kind === kind);
    return attr(`${kind}Height`, part?.visible ? part.height : kind === 'detail' || part ? 0 : undefined);
  }).join('');
  const hasTotals = totals.size > 0;
  if (hasTotals) imports.value(RUNTIME, 'useFormTotals');
  const meta = literal({
    id: form.id, view: form.view.kind, window: form.window, permissions: form.permissions,
  });
  const binding = entity ? `, source: { entity: entities[${str(entity.id)}], order: ${literal(source?.order ?? [])}, updatable: ${source?.write !== undefined} }` : '';
  return `${imports.toString()}

export const definition = { ...${meta}${binding} } satisfies FormDef;
const filters = ${literal(source?.filter?.terms ?? [])} as const;
${hasTotals ? `const totalsToRead = ${literal([...totals.values()])} as const;\n` : ''}
${helpers.join('\n')}

export function ${form.component}(props: FormProps): ReactElement {
  const values${values.length > 0 ? ': Readonly<Record<string, (row: RecordRow | null) => FieldValue>>' : ''} = { ${values.join(',\n')} };
  const form = useDisplayedForm(definition, props, values, filters);
  ${hasTotals ? 'const totals = useFormTotals(form.store, totalsToRead);' : ''}
  return <div data-rfm-form-scope="" data-rfm-form-loading={form.filterStatus === 'waiting'${hasTotals ? ' || totals.loading' : ''}}>
    <FormPage store={form.store} {...(props.insideWidth === undefined ? {} : { insideWidth: props.insideWidth })}
      {...(props.insideHeight === undefined ? {} : { insideHeight: props.insideHeight })}
      ${attributes({ width: form.width, navigationButtons: form.navigationButtons, recordSelectors: form.recordSelectors, caption: form.caption })}
      ${dimensions}${display} />
    {form.message && <output role="status">{form.message}</output>}
    {form.filterMessage && <output role={form.filterStatus === 'error' ? 'alert' : 'status'}
      data-rfm-form-error={form.filterStatus === 'error' ? '' : undefined}>{form.filterMessage}</output>}
    ${hasTotals ? '{totals.error && <output role="alert" data-rfm-form-error="">{totals.error}</output>}' : ''}
  </div>;
}
`;
}
