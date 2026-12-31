import { useEffect, type ReactNode } from "react";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";

interface DetailTab {
  id: string;
  label: string;
  content: ReactNode;
}

interface KeyDetailsTabsProps {
  tabs: DetailTab[];
  selectedTab: string;
  onSelectTab: (tab: string) => void;
  feedback?: ReactNode;
}

export default function KeyDetailsTabs({ tabs, selectedTab, onSelectTab, feedback }: KeyDetailsTabsProps) {
  const activeTab = tabs.some((tab) => tab.id === selectedTab) ? selectedTab : "value";

  useEffect(() => {
    if (selectedTab !== activeTab) onSelectTab(activeTab);
  }, [activeTab, selectedTab, onSelectTab]);

  return (
    <Tabs value={activeTab} onValueChange={onSelectTab} className="flex min-h-0 flex-auto flex-col">
      <TabsList className="mb-4 mt-2 max-w-full shrink-0 justify-start self-start overflow-x-auto" aria-label="键详情分区">
        {tabs.map((tab) => (
          <TabsTrigger key={tab.id} value={tab.id} className="shrink-0 text-xs">
            {tab.label}
          </TabsTrigger>
        ))}
      </TabsList>
      {tabs.map((tab) => (
        // 始终挂载：切换分区时保留未保存的草稿和进行中的操作。
        <TabsContent
          key={tab.id}
          value={tab.id}
          forceMount
          hidden={activeTab !== tab.id}
          className="relative mt-0 min-h-0 min-w-0 flex-auto overflow-auto overscroll-contain [scrollbar-gutter:stable]"
        >
          {activeTab === tab.id ? feedback : null}
          {tab.content}
        </TabsContent>
      ))}
    </Tabs>
  );
}
