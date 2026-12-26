import { screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { renderPage } from "@/test/renderPage";
import { ProposalDocumentNotes } from "./ProposalDocumentNotes";

describe("ProposalDocumentNotes", () => {
  it("tells the reviewer each thing once", () => {
    const preview = { kind: "stale_preview", part: "Preview/PrvText.txt" };
    renderPage(
      <ProposalDocumentNotes language="ko" notes={[preview, preview, { kind: "not_tracked" }, null]} />,
    );
    const items = screen.getAllByRole("listitem").map((item) => item.textContent);
    expect(items).toHaveLength(2);
    expect(items[0]).toContain("미리보기");
    expect(items[1]).toContain("기록에 남지 않습니다");
  });

  it("stays away when there is nothing to tell", () => {
    renderPage(
      <>
        <ProposalDocumentNotes language="en" notes={undefined} />
        <ProposalDocumentNotes language="en" notes={[{ kind: "later" }]} />
      </>,
    );
    expect(screen.queryByTestId("proposal-document-notes")).toBeNull();
  });
});
