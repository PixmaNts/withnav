import { describe, expect, it } from "vitest"
import { passwordMayTravel } from "./transport"

/** The cases of the server's own test (`crates/assistant/tests/host_sign_in.rs`), as the browser writes each address. */
describe("the address a password may travel to", () => {
  it.each([
    ["http://127.0.0.1:8711", true], ["http://[::1]:8711", true], ["http://localhost:9000", true], ["http://LOCALHOST", true],
    ["http://10.1.2.3:8711", true], ["http://172.31.0.4:8711", true], ["http://192.168.1.4:8711", true], ["http://169.254.1.1", true],
    ["http://100.64.0.10:8711", true], ["http://[fd7a:115c:a1e0::1]:8711", true], ["http://[fe80::1]", true], ["http://[::ffff:192.168.1.4]", true],
    ["https://assistant.example", true], ["https://203.0.113.5", true],
    ["http://203.0.113.5:8711", false], ["http://172.32.0.4", false], ["http://100.128.0.1", false], ["http://100.63.0.1", false],
    ["http://[2001:db8::1]", false], ["http://[fd::1]", false], ["http://[::ffff:203.0.113.5]:8711", false], ["http://0.0.0.0:8711", false],
    ["http://assistant.example", false], ["http://10.0.0.1.example", false], ["http://box.tail.ts.net", false], ["http://localhost.example", false],
  ])("%s: %s", (url, expected) => { expect(passwordMayTravel(new URL(url))).toBe(expected) })
})
