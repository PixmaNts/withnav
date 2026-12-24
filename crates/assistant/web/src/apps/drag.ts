import type { DragEvent } from "react"
import { changeApps } from "./client"
import { drop, settle } from "./model"

const TYPE = "text/x-bosco-app"

/** What makes a line of the bar movable by drag, and a place to drop another on. `pages` are those there are. */
export function dragProps(key: string, pages: string[]) {
  return {
    draggable: true,
    onDragStart: (e: DragEvent) => { e.stopPropagation(); e.dataTransfer.setData(TYPE, key) },
    onDragOver: (e: DragEvent) => { if (e.dataTransfer.types.includes(TYPE)) { e.preventDefault(); e.stopPropagation() } },
    onDrop: (e: DragEvent) => {
      const from = e.dataTransfer.getData(TYPE)
      if (!from) return
      e.preventDefault()
      e.stopPropagation()
      void changeApps((a) => drop(settle(a, pages), from, key))
    },
  }
}
