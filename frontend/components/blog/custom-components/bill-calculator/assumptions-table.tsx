"use client";

import { type Figure, VENDORS } from "./model";
import { formatDate } from "./steps";

interface Props {
  onSource: (vendor: string) => void;
}

const FigureLine = ({ figure, vendor, onSource }: { figure: Figure; vendor: string; onSource: Props["onSource"] }) => (
  <span className="block">
    {figure.text}{" "}
    {figure.source === "assumption" ? (
      <span className="text-yellow-300/80">(assumption)</span>
    ) : (
      <a
        href={figure.source.url}
        target="_blank"
        rel="noopener noreferrer"
        onClick={() => onSource(vendor)}
        className="text-foreground-400 underline hover:text-white"
      >
        ({figure.source.label})
      </a>
    )}
  </span>
);

// Every figure behind every estimate, with where it comes from. Cards below
// `md`, a table above, like the results.
const AssumptionsTable = ({ onSource }: Props) => (
  <div className="flex flex-col gap-2">
    <p className="text-sm text-white">How each platform is priced</p>
    <ul className="flex flex-col gap-3 text-xs md:hidden">
      {VENDORS.map((v) => (
        <li key={v.id} className="flex flex-col gap-1 text-foreground-300">
          <span className="text-foreground-200">
            {v.name} · {v.billingUnit} · checked {formatDate(v.checkedOn)}
          </span>
          {v.figures.map((f) => (
            <FigureLine key={f.text} figure={f} vendor={v.id} onSource={onSource} />
          ))}
        </li>
      ))}
    </ul>
    <div className="typeset-scroll hidden md:block">
      <table>
        <thead>
          <tr>
            <th>Platform</th>
            <th>Billing unit</th>
            <th>Figures used and sources</th>
          </tr>
        </thead>
        <tbody>
          {VENDORS.map((v) => (
            <tr key={v.id}>
              <td>
                <span className="flex flex-col gap-0.5">
                  <span className="text-white">{v.name}</span>
                  <span className="text-xs text-foreground-400">checked {formatDate(v.checkedOn)}</span>
                </span>
              </td>
              <td className="text-xs">{v.billingUnit}</td>
              <td className="text-xs">
                {v.figures.map((f) => (
                  <FigureLine key={f.text} figure={f} vendor={v.id} onSource={onSource} />
                ))}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  </div>
);

export default AssumptionsTable;
