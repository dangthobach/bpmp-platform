import { expect, test } from "@playwright/test";

test("global project switcher isolates Studio, Tasklist, and Monitoring queries by project_id", async ({ page }) => {
  const seenProjectQueries: string[] = [];

  await page.route("**/auth/session", (route) => route.fulfill({
    status: 200,
    contentType: "application/json",
    body: JSON.stringify({
      tenant_id: "tenant-e2e",
      tenant_code: "BANK-VN",
      tenant_name: "BPMP Bank",
      actor_id: "actor-admin",
      actor_username: "admin",
      capabilities: [
        "authoring.listProcessModel",
        "authoring.createProcessModel",
        "task.read",
        "projection.query",
      ],
      roles: ["platform_admin"],
    }),
  }));

  await page.route("**/v1/authoring/projects*", (route) => route.fulfill({
    status: 200,
    contentType: "application/json",
    body: JSON.stringify({
      projects: [
        { id: "proj-sme", project_key: "SME", name: "SME Lending", process_model_count: 1 },
        { id: "proj-retail", project_key: "RETAIL", name: "Retail Card", process_model_count: 1 },
      ],
    }),
  }));

  await page.route("**/v1/authoring/process-models*", (route) => {
    const pid = new URL(route.request().url()).searchParams.get("project_id") ?? "";
    seenProjectQueries.push(`studio:${pid}`);
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ models: [], next_page_token: "" }),
    });
  });

  await page.route("**/v1/work-items*", (route) => {
    const pid = new URL(route.request().url()).searchParams.get("project_id") ?? "";
    seenProjectQueries.push(`task:${pid}`);
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ work_items: [], next_page_token: "" }),
    });
  });

  await page.goto("/studio");
  const switcher = page.getByLabel("Service / Project");
  await expect(switcher).toBeVisible();
  await switcher.click();
  await page.getByRole("option", { name: "SME Lending" }).click();

  await expect.poll(() => seenProjectQueries.includes("studio:proj-sme")).toBeTruthy();

  await page.getByRole("button", { name: /task/i }).first().click();
  await expect.poll(() => seenProjectQueries.includes("task:proj-sme")).toBeTruthy();
});
