import { useState, type RefObject } from "react"
import { EyeIcon, EyeSlashIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"

export type TextFieldProps = {
  id: string
  label: string
  value: string
  onChange: (value: string) => void
  /** What is wrong with it, announced and written under it. */
  problem?: string
  help?: string
  field?: RefObject<HTMLInputElement | null>
  required?: boolean
}

/** What an input and the lines under it share: the error replaces the help as its description. */
export const described = ({ id, problem, help }: TextFieldProps) => ({
  "aria-invalid": problem ? true : undefined,
  "aria-describedby": problem ? `${id}-error` : help ? `${id}-help` : undefined,
})

export function Below({ id, problem, help }: TextFieldProps) {
  if (problem) return <p id={`${id}-error`} role="alert" className="m-0 text-meta font-medium text-destructive">{problem}</p>
  return help ? <p id={`${id}-help`} className="m-0 text-meta text-muted-foreground">{help}</p> : null
}

/** The owner's e-mail: the user name a password manager keeps with the password. */
export function EmailField(props: TextFieldProps) {
  const { id, label, value, onChange, field, required = true } = props
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Input ref={field} id={id} name="email" type="email" autoComplete="username" spellCheck={false} enterKeyHint="next" required={required}
        className="h-11" value={value} {...described(props)} onChange={(event: { target: { value: string } }) => onChange(event.target.value)} />
      <Below {...props} />
    </Field>
  )
}

/** A password, with a button that shows what is typed. `kind` tells a password manager to fill it or to make one. */
export function PasswordField(props: TextFieldProps & { kind: "current" | "new" }) {
  const { id, label, value, onChange, field, kind, required = true } = props
  const [shown, setShown] = useState(false)
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <div className="relative">
        <Input ref={field} id={id} name={id} type={shown ? "text" : "password"} autoComplete={`${kind}-password`} autoCapitalize="none" spellCheck={false}
          required={required} className="h-11 pr-12" value={value} {...described(props)}
          onChange={(event: { target: { value: string } }) => onChange(event.target.value)} />
        <Button type="button" variant="ghost" size="icon" aria-label="Afficher le mot de passe" aria-pressed={shown} aria-controls={id}
          className="absolute inset-y-0.5 right-0.5 size-10" onClick={() => setShown(!shown)}>
          {shown ? <EyeSlashIcon aria-hidden /> : <EyeIcon aria-hidden />}
        </Button>
      </div>
      <Below {...props} />
    </Field>
  )
}
