import { screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { renderPage } from "@/test/renderPage";
import { HealthView } from "./SystemViews";

it("reports host reachability independently from authentication", () => {
  renderPage(<HealthView data={{ access: { externally_reachable: true, require_auth: true } }} />, { language: "en" });
  expect(screen.getByText(/other devices · Sign-in required/)).toBeVisible();
  renderPage(<HealthView data={{ access: { externally_reachable: false, require_auth: false } }} />, { language: "en", mode: "basic" });
  expect(screen.getByText(/Only this device.*Check authentication/)).toBeVisible();
});
