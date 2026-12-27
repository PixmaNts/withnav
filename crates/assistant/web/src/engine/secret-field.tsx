import { useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { typo } from "../display/values"

/** A secret typed for Bosco's vault: it goes there and nowhere else, and the field is emptied once sent. */
export function SecretField({ id, label, send }: { id: string; label: string; send: (value: string) => Promise<boolean> }) {
  const [value, setValue] = useState("")
  const [busy, setBusy] = useState(false)
  return (
    <form className="flex min-w-0 flex-col gap-2" onSubmit={async (event) => {
      event.preventDefault()
      setBusy(true)
      if (await send(value)) setValue("")
      setBusy(false)
    }}>
      <Field>
        <FieldLabel htmlFor={id}>{label}</FieldLabel>
        <Input id={id} type="password" autoComplete="off" value={value} onChange={(event: { target: { value: string } }) => setValue(event.target.value)} />
      </Field>
      <p className="m-0 text-meta text-muted-foreground">{typo("Il va directement dans le coffre des secrets. Il n’entre ni dans la conversation ni chez le modèle.")}</p>
      <div><Button type="submit" variant="outline" className="pointer-coarse:min-h-11" disabled={busy || !value.trim()}>Enregistrer dans le coffre</Button></div>
    </form>
  )
}
