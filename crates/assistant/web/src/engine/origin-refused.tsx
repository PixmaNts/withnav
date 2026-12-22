import { useSyncExternalStore } from "react"
import { Button } from "@/components/ui/button"
import { Banner } from "./admin/parts"
import { clearOriginRefused, originRefused, subscribe } from "./origin-refused-store"

export { clearOriginRefused }

/** Why nothing can be changed from this address, and what corrects it; nothing until a change was refused for it. */
export function OriginRefused() {
  if (!useSyncExternalStore(subscribe, originRefused, () => false)) return null
  return (
    <Banner tone="bad" title="Cette adresse n’est pas acceptée : aucun changement n’est possible d’ici." data-section="origin-refused"
      actions={<Button size="sm" variant="outline" onClick={clearOriginRefused}>Fermer</Button>}>
      Vous êtes sur <code className="font-mono [overflow-wrap:anywhere]">{location.origin}</code>. Ouvrez l’assistant à son adresse publique. Si
      c’est elle qui est fausse, corrigez-la dans Administration › Réglages › Adresse publique, depuis une adresse acceptée, ou lancez{" "}
      <code className="font-mono">serve</code> avec <code className="font-mono [overflow-wrap:anywhere]">--public-origin {location.origin}</code>.
    </Banner>
  )
}
