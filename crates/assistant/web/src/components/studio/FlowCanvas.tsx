// The decision flow, drawn with the InstinctFlow card anatomy (docs/design/INSTINCTFLOW.md) on
// React Flow. Read-only: the owner pans and replays samples; changes go through the Coordinator.
// Heights are fixed (header 26 · body 40 · run strip 20 · 20 per port) so every output handle sits
// on its port row and the wires line up with the prototype's geometry.

import "@xyflow/react/dist/style.css";
import { memo, useMemo, useState } from "react";
import { Background, BackgroundVariant, Handle, Position, ReactFlow, type Edge, type Node, type NodeProps } from "@xyflow/react";
import type { DecisionGraph, FlowNodeType } from "@/api/types";
import { SectionLabel } from "@/components/Chip";
import { cn } from "@/lib/utils";
import { Seg } from "./Seg";

const NODE_W = 168;
const HEAD = 26;

const TAG_COLOR: Record<FlowNodeType, string> = {
  TRIGGER: "var(--bl)",
  CHOICE: "var(--at)",
  NOUL: "var(--at)",
  ACTION: "var(--gr)",
  "SUB-FLOW": "var(--pu)",
};

type CardData = DecisionGraph["nodes"][number] & { run: string | null };
type CardNode = Node<CardData, "card">;

const hidden: React.CSSProperties = { opacity: 0, width: 1, height: 1, minWidth: 0, minHeight: 0, border: 0, pointerEvents: "none" };
const portDot: React.CSSProperties = {
  width: 9,
  height: 9,
  minWidth: 0,
  minHeight: 0,
  borderRadius: "50%",
  border: "1.5px solid var(--mu)",
  background: "var(--sf)",
  pointerEvents: "none",
};

function Card({ data }: NodeProps<CardNode>) {
  const reached = data.run !== null;
  return (
    <div
      className="rounded-lg border bg-card text-foreground"
      style={{
        width: NODE_W,
        borderColor: reached ? "color-mix(in srgb, var(--ac) 55%, var(--bd))" : "var(--bd)",
        opacity: reached ? 1 : 0.55,
      }}
    >
      <Handle type="target" position={Position.Left} isConnectable={false} style={{ ...hidden, top: HEAD / 2 }} />
      <div className="flex items-center gap-1.5 border-b border-border px-2" style={{ height: HEAD }}>
        <span className="font-mono text-[9.5px] font-semibold tracking-[0.04em]" style={{ color: TAG_COLOR[data.type] }}>
          {data.type}
        </span>
        <span className="min-w-0 truncate font-mono text-[11.5px] font-medium" title={data.name}>
          {data.name}
        </span>
      </div>
      <div className="h-10 overflow-hidden px-2 py-1 text-[11.5px] leading-[1.35] text-muted-foreground">{data.body}</div>
      <div className={cn("flex h-5 items-center border-t border-border px-2 font-mono text-[10.5px]", reached ? "bg-tint text-foreground" : "text-muted-foreground")}>
        <span className="truncate">{data.run ?? "not reached"}</span>
      </div>
      {data.ports.map((p, i) => (
        <div key={`${i}:${p}`} className="relative flex h-5 items-center justify-end border-t border-border px-2.5 font-mono text-[11px]">
          {p}
          <Handle type="source" id={String(i)} position={Position.Right} isConnectable={false} style={portDot} />
        </div>
      ))}
    </div>
  );
}

// Defined once, outside render: React Flow re-mounts every card when this object changes.
const nodeTypes = { card: memo(Card) };

export function FlowCanvas({ graph }: { graph: DecisionGraph }) {
  const [sampleId, setSampleId] = useState(graph.samples[0]?.id ?? "");
  const sample = graph.samples.find((s) => s.id === sampleId) ?? graph.samples[0] ?? null;

  const nodes = useMemo(
    (): CardNode[] =>
      graph.nodes.map((n) => ({
        id: n.id,
        type: "card",
        position: { x: n.x, y: n.y },
        data: { ...n, run: sample?.reached[n.id] ?? null },
        draggable: false,
        selectable: false,
        connectable: false,
      })),
    [graph.nodes, sample],
  );

  const edges = useMemo((): Edge[] => {
    const taken = new Set(sample?.taken ?? []);
    return graph.wires.map((w) => {
      const key = `${w.from}:${w.port}>${w.to}`;
      const on = taken.has(key);
      return {
        id: key,
        source: w.from,
        sourceHandle: String(w.port),
        target: w.to,
        type: "default",
        selectable: false,
        focusable: false,
        zIndex: on ? 1 : 0,
        style: on
          ? { stroke: "var(--ac)", strokeWidth: 2.2 }
          : { stroke: "var(--mu)", strokeWidth: 1.2, strokeDasharray: "4 4" },
      };
    });
  }, [graph.wires, sample]);

  return (
    <>
      <p className="mt-3 mb-2.5 text-[12.5px] leading-normal text-muted-foreground">
        <span className="font-mono">{graph.name}</span> {graph.intro}
      </p>
      <div
        className="h-[406px] overflow-hidden rounded-lg border border-border bg-panel"
        role="img"
        aria-label={`Decision flow ${graph.name}${sample ? `. ${sample.label}: ${sample.path}` : ""}`}
      >
        <ReactFlow<CardNode, Edge>
          nodes={nodes}
          edges={edges}
          nodeTypes={nodeTypes}
          nodesDraggable={false}
          nodesConnectable={false}
          nodesFocusable={false}
          edgesFocusable={false}
          elementsSelectable={false}
          panOnDrag
          zoomOnScroll={false}
          zoomOnDoubleClick={false}
          preventScrolling={false}
          deleteKeyCode={null}
          fitView
          fitViewOptions={{ padding: 0.04, maxZoom: 1, minZoom: 0.5 }}
          minZoom={0.4}
          maxZoom={1.4}
          proOptions={{ hideAttribution: true }}
          style={{ background: "transparent" }}
        >
          <Background variant={BackgroundVariant.Dots} gap={16} size={1} color="var(--bd)" />
        </ReactFlow>
      </div>
      {sample && (
        <div className="ui-card mt-2.5 flex flex-col gap-2 px-3 py-2.5">
          <div className="flex flex-wrap items-center gap-2">
            <SectionLabel>Replay</SectionLabel>
            <Seg label="Replay sample" value={sample.id} options={graph.samples.map((s) => ({ id: s.id, label: s.label }))} onChange={setSampleId} />
            <span className="ml-auto font-mono text-[11.5px] text-muted-foreground">{sample.stats}</span>
          </div>
          <div className="font-mono text-[12px] leading-normal [overflow-wrap:anywhere]">{sample.path}</div>
        </div>
      )}
    </>
  );
}
