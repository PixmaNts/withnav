import { useEffect } from "react"
import { Command, CommandDialog, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList, CommandSeparator, CommandShortcut } from "@/components/ui/command"
import { useShell } from "@/shell/shell"
import { useNav } from "./store"

type Cmd = { value: string; label: string; group: string; hint: string; run: () => void }

// Opened from the keyboard many times a day: no open/close animation.
export function Palette() {
  const { paletteOpen, set, agent, waiting } = useNav()
  const { setScreen, screen } = useShell()
  useEffect(() => {
    const on = (e: KeyboardEvent) => { if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") { e.preventDefault(); set((s) => ({ paletteOpen: !s.paletteOpen })) } }
    window.addEventListener("keydown", on); return () => window.removeEventListener("keydown", on)
  }, [set])
  const go = (sc: string) => () => { set({ paletteOpen: false }); setScreen(sc) }
  const cmds: Cmd[] = [
    { value: "agent", label: `Switch agent to ${agent === "build" ? "plan" : "build"}`, group: "Agent", hint: "tab", run: () => set({ agent: agent === "build" ? "plan" : "build", paletteOpen: false }) },
    { value: "model", label: "Model for this session…", group: "Agent", hint: "/model", run: () => { set({ paletteOpen: false, pickerOpen: true }); if (screen !== "session") setScreen("session") } },
    { value: "sub", label: "Open subagent: vigie", group: "Agent", hint: "ctrl+t", run: go("subagent") },
    { value: "lux", label: "Ask Lux", group: "Agent", hint: "/delegate", run: go("session") },
    { value: "goal", label: "Set or show the goal", group: "Nav", hint: "/goal", run: () => set({ paletteOpen: false, panel: "session" }) },
    { value: "remember", label: "Remember…", group: "Nav", hint: "/remember", run: go("session") },
    { value: "forget", label: "Forget…", group: "Nav", hint: "/forget", run: go("memory") },
    { value: "memory", label: "Open memory", group: "Nav", hint: "/memory", run: go("memory") },
    { value: "intent", label: "Edit intent record", group: "Nav", hint: "/intent", run: () => set({ paletteOpen: false, panel: "intent" }) },
    { value: "pipeline", label: "Edit pipeline", group: "Nav", hint: "ctrl+l", run: go("pipeline") },
    { value: "replay", label: "Replay trigger log", group: "Nav", hint: "/replay", run: go("pipeline") },
    { value: "waiting", label: `Waiting for you (${waiting.length})`, group: "Session", hint: "g w", run: go("needs") },
    { value: "new", label: "New session", group: "Session", hint: "/new", run: go("session") },
    { value: "projects", label: "Projects and groups", group: "Session", hint: "", run: go("projects") },
    { value: "studio", label: "InstinctFlow studio", group: "Extensions", hint: "", run: go("studio") },
    { value: "skill", label: "Run skill…", group: "Extensions", hint: "/skill", run: go("session") },
    { value: "settings", label: "Settings", group: "Extensions", hint: "/config", run: go("settings") },
  ]
  const groups = [...new Set(cmds.map((c) => c.group))]
  return (
    <CommandDialog open={paletteOpen} onOpenChange={(o) => { set({ paletteOpen: o }); if (!o && screen === "palette") setScreen("session") }} title="Command palette" className="duration-0 data-open:animate-none data-closed:animate-none sm:max-w-lg">
      <Command onAction={(v: string) => cmds.find((c) => c.value === v)?.run()}>
        <CommandInput aria-label="Search commands" placeholder="Type a command or search…" />
        <CommandEmpty>No command matches.</CommandEmpty>
        <CommandList>
          {groups.map((g, i) => (
            <div key={g}>
              {i > 0 && <CommandSeparator />}
              <CommandGroup heading={g}>
                {cmds.filter((c) => c.group === g).map((c) => (
                  <CommandItem key={c.value} value={c.value} keywords={[c.label, c.hint]}>
                    <span>{c.label}</span>{c.hint && <CommandShortcut>{c.hint}</CommandShortcut>}
                  </CommandItem>
                ))}
              </CommandGroup>
            </div>
          ))}
        </CommandList>
      </Command>
    </CommandDialog>
  )
}
