import type { WorkTab } from "@/lib/router";

export function WorkScreen({ tab }: { tab: WorkTab }) {
  return <div>Work · {tab}</div>;
}
