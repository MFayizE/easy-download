import assert from "node:assert/strict";

/** The extension opens this page once after the installation, as the active tab. The scripts need their own. */
export async function closeWelcomePage(context) {
  const isWelcome = (page) => page.url().endsWith("/welcome.html");
  for (let i = 0; i < 100 && !context.pages().some(isWelcome); i++) {
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  const pages = context.pages().filter(isWelcome);
  assert.equal(pages.length, 1, "the welcome page opens once after the installation");
  await pages[0].close();
}
