import { JsonForms } from '@jsonforms/react'
import { vanillaCells, vanillaRenderers } from '@jsonforms/vanilla-renderers'
import type { JsonSchema, UISchemaElement } from '@jsonforms/core'

interface Props {
  schema: Record<string, unknown>
  uischema?: Record<string, unknown> | null
  data: unknown
  onChange: (data: unknown, errorCount: number) => void
}

/** Renders a form for a JSON schema using JSON Forms. */
export function SchemaForm({ schema, uischema, data, onChange }: Props) {
  return (
    <div className="jsonforms">
      <JsonForms
        schema={schema as JsonSchema}
        uischema={(uischema ?? undefined) as UISchemaElement | undefined}
        data={data}
        renderers={vanillaRenderers}
        cells={vanillaCells}
        validationMode="ValidateAndShow"
        onChange={({ data, errors }) => onChange(data, errors?.length ?? 0)}
      />
    </div>
  )
}
