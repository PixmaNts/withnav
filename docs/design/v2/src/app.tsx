import { ShellView, type Product } from "@/shell/shell"
import { AssistantApp, ASSISTANT_SCREENS } from "@/assistant/app"
import { WithNavApp, WITHNAV_SCREENS } from "@/withnav/app"

export function App() {
  return (
    <ShellView
      screens={{ assistant: ASSISTANT_SCREENS, withnav: WITHNAV_SCREENS }}
      render={(p: Product) => (p === "assistant" ? <AssistantApp key="a" /> : <WithNavApp key="w" />)}
    />
  )
}
