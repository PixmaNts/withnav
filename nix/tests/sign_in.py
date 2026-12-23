"""Sets Authelia up on Bosco's page, links alice's account, then signs in from new browsers."""

import json
import sys

from playwright.sync_api import expect, sync_playwright

BOSCO = "https://bosco.example.test"


def ways(page):
    """What the sign-in screen may offer to the browser of `page`."""
    ask = "async () => (await (await fetch('/api/v1/sign-in')).json()).ways.map((way) => way.kind)"
    return sorted(page.evaluate(ask))


def at_authelia(page, name):
    page.wait_for_url("https://auth.example.test/**")
    page.locator("#username-textfield").fill(name)
    page.locator("#password-textfield").fill("password")
    page.locator("#sign-in-button").click()
    page.locator("#openid-consent-accept").click()
    page.wait_for_url(f"{BOSCO}/**")


def main(browser_path, link, secret):
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=browser_path, args=["--no-sandbox"])

        def stranger():
            # The machine of the browser does not know the authority of the test.
            context = browser.new_context(ignore_https_errors=True, locale="fr-FR")
            context.set_default_timeout(30_000)
            return context.new_page()

        page = owner = stranger()
        try:
            page.goto(link)
            page.wait_for_url(lambda url: "#pair=" not in url)
            page.wait_for_load_state("networkidle")
            seen = {"before": ways(page)}
            page.goto(f"{BOSCO}/#administration/connexion")
            page.reload()
            settings = page.locator("[data-section=admin-oidc]")
            settings.locator("#oidc-issuer").fill("https://auth.example.test")
            settings.get_by_role("button", name="Vérifier", exact=True).click()
            expect(settings.get_by_role("status").filter(has_text="répond bien")).to_be_visible()
            settings.locator("#oidc-client-id").fill("bosco")
            settings.locator("#oidc-client-secret").fill(secret)
            settings.locator("#oidc-name").fill("Authelia")
            settings.get_by_role("button", name="Enregistrer", exact=True).click()
            settings.get_by_role("button", name="Lier mon identité", exact=True).click()
            at_authelia(page, "alice")
            page.wait_for_load_state("networkidle")
            seen["after"] = ways(page)

            page = stranger()
            page.goto(BOSCO)
            page.get_by_role("button", name="Se connecter avec Authelia").click()
            at_authelia(page, "alice")
            devices = "async () => (await (await fetch('/api/v1/admin/devices')).json()).devices"
            page.wait_for_load_state("networkidle")
            seen["signed_in_with"] = page.evaluate(devices)[0]["opened_with"]

            page = stranger()
            page.goto(BOSCO)
            page.get_by_role("button", name="Se connecter avec Authelia").click()
            at_authelia(page, "mallory")
            page.wait_for_load_state("networkidle")
            status = "async () => (await fetch('/api/v1/admin/devices')).status"
            seen["mallory_refused"] = page.evaluate(status) == 401
            assert owner.evaluate(status) == 200
        except Exception:
            page.screenshot(path="/tmp/failure.png")
            print(page.url, page.locator("body").inner_text(), sep="\n")
            raise
        browser.close()
    print(json.dumps(seen))


main(*sys.argv[1:])
