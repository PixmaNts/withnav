import type { StudioTab } from "@/lib/router";

export default function StudioScreen({ id, tab }: { id: string; tab: StudioTab }) {
  return <div>Studio {id} · {tab}</div>;
}
