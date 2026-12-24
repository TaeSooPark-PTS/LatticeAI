import * as React from "react";
import type { Schema } from "@/api/packs";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { choices, fromLines, initial, labelOf, shapeOf } from "./schema";

type FieldProps = {
  id: string;
  name: string;
  schema: Schema;
  value: unknown;
  needed: boolean;
  onChange: (value: unknown) => void;
};

const asRecord = (value: unknown) => (value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : {});
const asList = (value: unknown) => (Array.isArray(value) ? value as unknown[] : []);
const plain = (value: unknown) => (value === undefined || value === null ? "" : String(value));

function JsonField({ id, value, onChange }: Pick<FieldProps, "id" | "value" | "onChange">) {
  const language = useAppStore((state) => state.language);
  const [text, setText] = React.useState(() => (value === undefined ? "" : JSON.stringify(value, null, 2)));
  const [bad, setBad] = React.useState(false);
  return (
    <>
      <Textarea id={id} value={text} aria-invalid={bad} className="font-mono text-xs" onChange={(event) => {
        const next = event.target.value;
        setText(next);
        try {
          onChange(next.trim() ? JSON.parse(next) : undefined);
          setBad(false);
        } catch {
          onChange(next);
          setBad(true);
        }
      }} />
      <p className="text-xs text-muted-foreground">{t(language, bad ? "packs.badJson" : "packs.json")}</p>
    </>
  );
}

function LinesField({ id, schema, value, onChange }: Pick<FieldProps, "id" | "schema" | "value" | "onChange">) {
  const language = useAppStore((state) => state.language);
  const [text, setText] = React.useState(() => asList(value).map(plain).join("\n"));
  return (
    <>
      <Textarea id={id} value={text} onChange={(event) => {
        setText(event.target.value);
        onChange(fromLines(event.target.value, schema.items));
      }} />
      <p className="text-xs text-muted-foreground">{t(language, "packs.lines")}</p>
    </>
  );
}

function Choice({ id, schema, value, needed, onChange }: Omit<FieldProps, "name">) {
  const known = choices(schema);
  return (
    <select id={id} value={value === undefined ? "" : String(known.indexOf(value))}
      className="h-10 rounded-md border border-input bg-background px-3 text-sm"
      onChange={(event) => onChange(event.target.value === "" ? undefined : known[Number(event.target.value)])}>
      {needed ? null : <option value="">—</option>}
      {known.map((choice, index) => <option key={plain(choice)} value={index}>{plain(choice)}</option>)}
    </select>
  );
}

function ListField({ id, schema, value, onChange }: Pick<FieldProps, "id" | "schema" | "value" | "onChange">) {
  const language = useAppStore((state) => state.language);
  const item = schema.items as Schema;
  const entries = asList(value);
  const full = entries.length >= (schema.maxItems ?? Infinity);
  return (
    <div className="flex flex-col gap-3">
      {entries.map((entry, index) => (
        <div key={`${entries.length}-${index}`} className="flex flex-col gap-2 rounded-md border border-border p-3">
          <Control id={`${id}-${index}`} schema={item} value={entry} needed
            onChange={(next) => onChange(entries.map((old, at) => (at === index ? next : old)))} />
          <Button type="button" size="sm" variant="ghost" className="self-end" onClick={() => onChange(entries.filter((_, at) => at !== index))}>
            {t(language, "packs.drop")}
          </Button>
        </div>
      ))}
      <Button type="button" size="sm" variant="outline" className="self-start" disabled={full} onClick={() => onChange([...entries, initial(item)])}>
        {t(language, "packs.add")}
      </Button>
    </div>
  );
}

function Control({ id, schema, value, needed, onChange }: Omit<FieldProps, "name">) {
  switch (shapeOf(schema)) {
    case "choice": return <Choice id={id} schema={schema} value={value} needed={needed} onChange={onChange} />;
    case "flag": return <input id={id} type="checkbox" className="h-5 w-5" checked={value === true} onChange={(event) => onChange(event.target.checked)} />;
    case "number": return (
      <Input id={id} type="number" step={schema.type === "integer" ? 1 : "any"} min={schema.minimum} max={schema.maximum} value={plain(value)}
        onChange={(event) => onChange(event.target.value === "" ? undefined : Number(event.target.value))} />
    );
    case "text": return <Input id={id} value={plain(value)} maxLength={schema.maxLength} onChange={(event) => onChange(event.target.value || (needed ? "" : undefined))} />;
    case "long": return <Textarea id={id} value={plain(value)} onChange={(event) => onChange(event.target.value || (needed ? "" : undefined))} />;
    case "lines": return <LinesField id={id} schema={schema} value={value} onChange={onChange} />;
    case "list": return <ListField id={id} schema={schema} value={value} onChange={onChange} />;
    case "group": return <SchemaForm id={id} schema={schema} value={value} onChange={onChange} />;
    default: return <JsonField id={id} value={value} onChange={onChange} />;
  }
}

function Field({ id, name, schema, value, needed, onChange }: FieldProps) {
  const language = useAppStore((state) => state.language);
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={id} className="text-sm font-medium">
        {labelOf(name)} {needed ? null : <span className="font-normal text-muted-foreground">{t(language, "packs.optional")}</span>}
      </label>
      {schema.description ? <p className="text-xs text-muted-foreground">{schema.description}</p> : null}
      <Control id={id} schema={schema} value={value} needed={needed} onChange={onChange} />
    </div>
  );
}

export function SchemaForm({ id, schema, value, onChange }: Pick<FieldProps, "id" | "schema" | "value" | "onChange">) {
  const record = asRecord(value);
  return (
    <div className="flex flex-col gap-4">
      {Object.entries(schema.properties as Record<string, Schema>).map(([key, property]) => (
        <Field key={key} id={`${id}-${key}`} name={key} schema={property} value={record[key]} needed={schema.required?.includes(key) ?? false}
          onChange={(next) => {
            const { [key]: _old, ...others } = record;
            onChange(next === undefined ? others : { ...others, [key]: next });
          }} />
      ))}
    </div>
  );
}
