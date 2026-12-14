import { shallow } from "zustand/shallow";

import { useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import TemplateViewToggle from "@/components/traces/trace-view/template-view-toggle";
import { useTraceViewTab } from "@/components/traces/trace-view/use-trace-view-tab";
import ViewToggle, { type ViewTab } from "@/components/traces/trace-view/view-toggle";
import { track } from "@/lib/posthog";

interface ViewDropdownProps {
  /** Tabs offered in the dropdown. The shared trace page passes tree/transcript
   *  only — Custom needs authenticated render-data access it doesn't have. */
  tabs?: ViewTab[];
}

export default function ViewDropdown({ tabs = ["tree", "transcript", "trajectory", "custom"] }: ViewDropdownProps) {
  const [tab, setTab] = useTraceViewTab();
  const { showTreeContent, setShowTreeContent } = useTraceViewBaseStore(
    (state) => ({
      showTreeContent: state.showTreeContent,
      setShowTreeContent: state.setShowTreeContent,
    }),
    shallow
  );

  const contentVisible = showTreeContent ?? true;

  const handleTabChange = (next: ViewTab) => {
    // The shared page offers tree/transcript only and shows any other stored tab as transcript.
    const shown = tabs.includes(tab) ? tab : "transcript";
    if (next !== shown) {
      track("traces", "view_switched", { from: shown, to: next });
    }
    setTab(next);
  };

  // The custom tab folds render templates into the dropdown, which needs a
  // TemplatePickerProvider above (absent on the shared trace page).
  if (tabs.includes("custom")) {
    return (
      <TemplateViewToggle
        tab={tab}
        onTabChange={handleTabChange}
        showContent={contentVisible}
        onToggleContent={() => setShowTreeContent(!contentVisible)}
        viewTabs={tabs.filter((t) => t !== "custom")}
      />
    );
  }

  return (
    <ViewToggle
      tab={tab}
      onTabChange={handleTabChange}
      showContent={contentVisible}
      onToggleContent={() => setShowTreeContent(!contentVisible)}
      tabs={tabs}
    />
  );
}
