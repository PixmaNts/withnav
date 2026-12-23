/** The two parts of an address that say how a password would travel to it; `location` has them. */
export type Address = Pick<Location, "protocol" | "hostname">

const privateV4 = (a: number, b: number) =>
  a === 127 || a === 10 || (a === 172 && b >= 16 && b < 32) || (a === 192 && b === 168) || (a === 169 && b === 254) || (a === 100 && b >= 64 && b < 128)

/**
 * Whether a password may be typed and sent at `address`: https, or plain http that stays on the machine or on a private
 * network, Tailscale included. The page asks for its own address, before it shows a field: the server can refuse a
 * password sent in clear, not prevent that it was. The server has the same rule (`private_host` in
 * `crates/assistant/src/web/sign_in.rs`): keep them alike. The browser gives a host in its shortest form, in lowercase.
 */
export function passwordMayTravel({ protocol, hostname }: Address): boolean {
  if (protocol === "https:") return true
  if (protocol !== "http:") return false
  if (hostname === "localhost" || hostname === "[::1]") return true
  const v4 = hostname.match(/^(\d+)\.(\d+)\.\d+\.\d+$/)
  if (v4) return privateV4(Number(v4[1]), Number(v4[2]))
  const mapped = hostname.match(/^\[::ffff:([0-9a-f]{1,4}):[0-9a-f]{1,4}\]$/)
  if (mapped) return privateV4(parseInt(mapped[1], 16) >> 8, parseInt(mapped[1], 16) & 0xff)
  // fc00::/7 for a private network, fe80::/10 for one link.
  return /^\[(f[cd][0-9a-f]{2}|fe[89ab][0-9a-f]):/.test(hostname)
}
