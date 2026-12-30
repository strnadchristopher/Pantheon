import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";

import { Markdown } from "./Markdown";

it.each(["# ", "#### ", "#\t", "# \r"])(
  "renders the text around an empty heading %j instead of hanging",
  (line) => {
    const html = renderToStaticMarkup(
      <Markdown content={`before\n${line}\nafter`} />,
    );
    expect(html).toContain("before");
    expect(html).toContain("after");
  },
);

it("keeps the text of a normal heading", () => {
  expect(renderToStaticMarkup(<Markdown content="## Title" />)).toMatch(
    /<h2[^>]*>.*Title.*<\/h2>/,
  );
});
