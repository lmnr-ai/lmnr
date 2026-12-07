import { strict as assert } from "node:assert";
import { test } from "node:test";

import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Line, LineChart } from "recharts";

import { ChartContainer } from "../components/ui/chart";

test("series names never reach a stylesheet", () => {
  const name = "x:red}body{display:none}[data-chart] {";
  const html = renderToStaticMarkup(
    createElement(ChartContainer, {
      config: { [name]: { label: name, color: "hsl(var(--chart-1))" } },
      children: createElement(LineChart, { data: [{ [name]: 1 }] }, createElement(Line, { dataKey: name })),
    })
  );

  assert.ok(!html.includes("<style"));
  assert.ok(!html.includes("display:none"));
});
