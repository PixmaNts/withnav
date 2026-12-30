/** Guards for what still crosses a boundary as raw JSON. */
export type Json = Record<string, unknown>

export const isObject = (v: unknown): v is Json => v !== null && typeof v === "object" && !Array.isArray(v)
export const objectValue = (v: unknown): Json | undefined => isObject(v) ? v : undefined
