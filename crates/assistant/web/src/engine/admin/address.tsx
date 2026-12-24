/** Letters outside ASCII in a host, or their ASCII spelling: what can pass for another address. */
const lookAlike = (url: string, origin: string) =>
  /[^\x00-\x7f]/.test(url.replace(/^[^:]*:\/\//, "").split(/[/?#]/)[0]) || origin.includes("xn--")

/** Where what is secret will really go: `origin` is the address's ASCII form, as the machine reads it. */
export function TokenTarget({ url, origin, token = true, secrets = [] }: { url: string; origin: string; token?: boolean; secrets?: string[] }) {
  return (
    <>
      {token && <p className="m-0 text-meta [overflow-wrap:anywhere]">Le jeton sera envoyé à <code className="font-mono">{origin}</code></p>}
      {secrets.map((name) => <p key={name} className="m-0 text-meta text-warn [overflow-wrap:anywhere]">Le secret « {name} » sera envoyé à <code className="font-mono">{origin}</code></p>)}
      {lookAlike(url, origin) && <p role="alert" className="m-0 text-meta text-warn">Attention : cette adresse contient des caractères non latins ou accentués, qui peuvent en imiter une autre. Vérifiez l’adresse réelle avant de saisir le jeton.</p>}
    </>
  )
}
