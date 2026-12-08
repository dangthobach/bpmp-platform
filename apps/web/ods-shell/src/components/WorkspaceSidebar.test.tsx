// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RemoteCatalogEntry } from "@ods/mfe-contract";
import { WorkspaceSidebar } from "./WorkspaceSidebar";

const remotes: RemoteCatalogEntry[] = [
  { name: "task-mfe", routeBasePath: "/tasks", entry: "https://assets.example/task/mf-manifest.json", exposedModule: "route", contractVersion: "1.0", minShellVersion: "1.0", requiredCapabilities: ["task.read"] },
  { name: "case-mfe", routeBasePath: "/cases", entry: "https://assets.example/case/mf-manifest.json", exposedModule: "route", contractVersion: "1.0", minShellVersion: "1.0", requiredCapabilities: ["case.read"] },
  { name: "admin-mfe", routeBasePath: "/admin", entry: "https://assets.example/admin/mf-manifest.json", exposedModule: "route", contractVersion: "1.0", minShellVersion: "1.0", requiredCapabilities: ["mdm.read"] },
];

beforeEach(() => {
  window.localStorage.clear();
});

afterEach(cleanup);

describe("WorkspaceSidebar", () => {
  it("renders OPS Portal sections and dispatches selection for Foundation & BPMP items", () => {
    const onSelect = vi.fn();
    const onOpenIntake = vi.fn();
    render(
      <WorkspaceSidebar
        remotes={remotes}
        filter=""
        activeRemoteName="case-mfe"
        intakeActive={true}
        collapsed={false}
        onSelect={onSelect}
        onOpenIntake={onOpenIntake}
        onToggleCollapsed={() => undefined}
      />,
    );

    expect(screen.getByText("OPS Portal")).toBeTruthy();
    expect(screen.getByText("Foundation Services")).toBeTruthy();
    expect(screen.getByText("Nextgen BPMP")).toBeTruthy();
    expect(screen.getByText("ODS")).toBeTruthy();

    const intakeButtons = screen.getAllByRole("button", { name: "Tạo hồ sơ" });
    expect(intakeButtons.some((btn) => btn.getAttribute("aria-current") === "page")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Tasklist" }));
    expect(onSelect).toHaveBeenCalledWith(remotes[0], "/tasks");

    fireEvent.click(intakeButtons[0]!);
    expect(onOpenIntake).toHaveBeenCalledOnce();
  });

  it("filters sidebar items without changing the available route list", () => {
    render(<WorkspaceSidebar remotes={remotes} filter="tasklist" activeRemoteName="case-mfe" collapsed={false} onSelect={() => undefined} onToggleCollapsed={() => undefined} />);

    expect(screen.getByRole("button", { name: "Tasklist" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Identity" })).toBeNull();
  });

  it("keeps the collapsed toggle accessible", () => {
    const onToggleCollapsed = vi.fn();
    render(<WorkspaceSidebar remotes={remotes} filter="" activeRemoteName="task-mfe" collapsed={true} onSelect={() => undefined} onToggleCollapsed={onToggleCollapsed} />);
    const toggle = screen.getByRole("button", { name: "Expand navigation" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(onToggleCollapsed).toHaveBeenCalledOnce();
  });

  it("supports pinning and unpinning favorites with persistence", () => {
    render(<WorkspaceSidebar remotes={remotes} filter="" activeRemoteName="case-mfe" collapsed={false} onSelect={() => undefined} onToggleCollapsed={() => undefined} />);

    // Default pinned are Tạo hồ sơ (intake) and Identity (identity) => 2
    expect(screen.getByText(/ĐÃ GHIM \(2\)/i)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Pin Tasklist to favorites" }));
    expect(screen.getByText(/ĐÃ GHIM \(3\)/i)).toBeTruthy();
    expect(window.localStorage.getItem("ods-shell:sidebar:v1")).toContain("tasklist");

    fireEvent.click(screen.getByRole("button", { name: "Unpin Tasklist from favorites" }));
    expect(screen.getByText(/ĐÃ GHIM \(2\)/i)).toBeTruthy();
  });

  it("opens Quick Access command palette via button or Ctrl+K and jumps to matched module", () => {
    const onSelect = vi.fn();
    render(<WorkspaceSidebar remotes={remotes} filter="" activeRemoteName="case-mfe" collapsed={false} onSelect={onSelect} onToggleCollapsed={() => undefined} />);

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const searchInput = screen.getByPlaceholderText(/Search by module name/i);
    fireEvent.change(searchInput, { target: { value: "allocation" } });
    fireEvent.click(screen.getByText("MDM, Allocation, Tenants & Audit"));
    expect(onSelect).toHaveBeenCalledWith(remotes[2], "/admin");
  });

  it("allows customizing sidebar preferences", () => {
    render(<WorkspaceSidebar remotes={remotes} filter="" activeRemoteName="case-mfe" collapsed={false} onSelect={() => undefined} onToggleCollapsed={() => undefined} />);

    fireEvent.click(screen.getByRole("button", { name: "Customize sidebar" }));
    fireEvent.click(screen.getByLabelText("Show module subtitles"));
    expect(screen.getByText("Customer cases & lifecycle")).toBeTruthy();
  });
});
