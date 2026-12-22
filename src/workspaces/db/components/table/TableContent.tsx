import {
  lazy,
  Suspense,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import {
  ChartColumn,
  Code,
  Link,
  List,
  Loader2,
  Table,
  Zap,
  type LucideIcon,
} from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsTrigger } from "@/components/ui/tabs";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useConnectionStore } from "../../stores/connectionStore";
import { ScrollTabsList } from "../common/ScrollTabsList";
import { TableStructure } from "./TableStructure";
import { TableData } from "./TableData";
import { TableSqlExamples } from "./TableSqlExamples";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { requestTableListSearchFocus } from "../../utils/tableListSearchFocus";
import { useDbWorkspaceActive } from "../../workspaceContext";

const IndexList = lazy(() =>
  import("../index/IndexList").then((m) => ({ default: m.IndexList }))
);
const TriggerList = lazy(() =>
  import("../trigger/TriggerList").then((m) => ({ default: m.TriggerList }))
);
const CreateTableSql = lazy(() =>
  import("../database/CreateTableSql").then((m) => ({
    default: m.CreateTableSql,
  }))
);
const ForeignKeyList = lazy(() =>
  import("../foreignKey/ForeignKeyList").then((m) => ({
    default: m.ForeignKeyList,
  }))
);

function LoadingIndicator({ label }: { label: string }) {
  return (
    <div
      role="status"
      className="flex items-center justify-center gap-2 p-6 text-xs text-muted-foreground"
    >
      <Loader2 className="h-4 w-4 animate-spin text-primary" aria-hidden="true" />
      {label}
    </div>
  );
}

function withLazyTab(children: ReactNode) {
  return (
    <Suspense fallback={<LoadingIndicator label="正在加载" />}>
      {children}
    </Suspense>
  );
}

interface ContentTab {
  key: string;
  label: string;
  icon: LucideIcon;
  children: ReactNode;
}

/**
 * 表详情的标签与面板。打开过的面板保持挂载，切走再切回时保留未提交的编辑、筛选与滚动位置。
 */
function ContentTabs({
  tabs,
  activeKey,
  onChange,
  title,
}: {
  tabs: ContentTab[];
  activeKey: string;
  onChange: (key: string) => void;
  title: string;
}) {
  const [visited, setVisited] = useState<readonly string[]>([activeKey]);
  if (!visited.includes(activeKey)) setVisited([...visited, activeKey]);

  return (
    <Tabs
      value={activeKey}
      onValueChange={onChange}
      activationMode="manual"
      className="flex min-h-0 flex-1 flex-col"
    >
      <div className="mb-3 flex shrink-0 items-center gap-4 border-0 border-b border-solid border-border">
        <ScrollTabsList
          activeValue={activeKey}
          aria-label="表详情"
          className="gap-6"
        >
          {tabs.map(({ key, label, icon: Icon }) => (
            <TabsTrigger
              key={key}
              value={key}
              className="shrink-0 gap-1.5 rounded-none border-0 border-b-2 border-solid border-transparent bg-transparent px-0 py-2.5 font-normal text-foreground focus-visible:-outline-offset-2 hover:text-primary focus-visible:ring-0 data-[state=active]:border-primary data-[state=active]:bg-transparent data-[state=active]:text-primary data-[state=active]:shadow-none"
            >
              <Icon className="h-3.5 w-3.5" aria-hidden="true" />
              {label}
            </TabsTrigger>
          ))}
        </ScrollTabsList>
        <span title={title} className="table-content-badge">
          {title}
        </span>
      </div>
      {tabs
        .filter(({ key }) => key === activeKey || visited.includes(key))
        .map(({ key, children }) => (
          <TabsContent
            key={key}
            value={key}
            forceMount
            hidden={key !== activeKey}
            // 由面板内部自行滚动，避免与外层高度叠加后滚动条闪烁。
            className="mt-0 min-h-0 flex-1 overflow-hidden data-[state=inactive]:hidden"
          >
            {children}
          </TabsContent>
        ))}
    </Tabs>
  );
}

export function TableContent() {
  const {
    selectedDatabase,
    selectedTable,
    selectedTableInfo,
    tableStructure,
    tableContentActiveTab,
    setTableContentActiveTab,
    ensureTableMetadata,
    selectDatabase,
    setTableSearch,
  } = useDatabaseStore(
    useShallow((s) => ({
      selectedDatabase: s.selectedDatabase,
      selectedTable: s.selectedTable,
      selectedTableInfo: s.selectedTableInfo,
      tableStructure: s.tableStructure,
      tableContentActiveTab: s.tableContentActiveTab,
      setTableContentActiveTab: s.setTableContentActiveTab,
      ensureTableMetadata: s.ensureTableMetadata,
      selectDatabase: s.selectDatabase,
      setTableSearch: s.setTableSearch,
    }))
  );
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const connId = activeConnection?.connId;
  const metadataScope = JSON.stringify([
    connId,
    selectedDatabase,
    selectedTable,
  ]);
  const [metadataError, setMetadataError] = useState<{
    scope: string;
    message: string;
  } | null>(null);
  const [metadataRetry, setMetadataRetry] = useState(0);
  const metadataReady = selectedTableInfo !== null && tableStructure !== null;

  const workspaceActive = useDbWorkspaceActive();

  useEffect(() => {
    if (!workspaceActive) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      const isMod = e.metaKey || e.ctrlKey;
      if (!isMod || e.key.toLowerCase() !== "f") return;
      if (!connId || !selectedDatabase) return;
      e.preventDefault();
      e.stopPropagation();
      setTableSearch(connId, selectedDatabase, { visible: true });
      requestTableListSearchFocus();
      void selectDatabase(connId, selectedDatabase);
    };
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [connId, selectedDatabase, selectDatabase, setTableSearch, workspaceActive]);

  useEffect(() => {
    if (!connId || !selectedDatabase || !selectedTable || metadataReady) return;
    let cancelled = false;
    void ensureTableMetadata(connId, selectedDatabase, selectedTable).catch(
      (error: unknown) => {
        if (!cancelled)
          setMetadataError({ scope: metadataScope, message: String(error) });
      }
    );
    return () => {
      cancelled = true;
    };
  }, [
    connId,
    selectedDatabase,
    selectedTable,
    metadataReady,
    metadataScope,
    metadataRetry,
    ensureTableMetadata,
  ]);

  const isView = selectedTableInfo?.table_type === "VIEW";
  const tableScopeKey = `${selectedDatabase ?? ""}|${selectedTable ?? ""}`;
  const capabilities = useMemo(
    () => getDatabaseCapabilities(activeConnection?.config.database_type),
    [activeConnection?.config.database_type]
  );
  const databaseType = normalizeDatabaseType(
    activeConnection?.config.database_type
  );

  const tabItems = useMemo(() => {
    const base: ContentTab[] = [];
    if (capabilities.tableBrowsing) {
      base.push({
        key: "data",
        label: "数据",
        icon: Table,
        children: <TableData key={`data:${tableScopeKey}`} />,
      });
    }
    base.push({
      key: "structure",
      label: "结构",
      icon: List,
      children: <TableStructure key={`structure:${tableScopeKey}`} />,
    });
    if (capabilities.indexManagement) {
      base.push({
        key: "indexes",
        label: "索引",
        icon: ChartColumn,
        children: withLazyTab(<IndexList />),
      });
    }
    if (capabilities.triggerManagement) {
      base.push({
        key: "triggers",
        label: "触发器",
        icon: Zap,
        children: withLazyTab(<TriggerList />),
      });
    }
    if (!isView && capabilities.foreignKeyManagement) {
      base.push({
        key: "foreignKeys",
        label: "外键",
        icon: Link,
        children: withLazyTab(<ForeignKeyList />),
      });
    }
    if (capabilities.schemaManagement && databaseType !== "sqlserver") {
      base.push({
        key: "createTable",
        label: "创建表",
        icon: Table,
        children: withLazyTab(<CreateTableSql />),
      });
    }
    if (capabilities.sqlEditor) {
      base.push({
        key: "sql",
        label: "SQL",
        icon: Code,
        children: <TableSqlExamples key={`sql:${tableScopeKey}`} />,
      });
    }
    return base;
  }, [capabilities, databaseType, isView, tableScopeKey]);

  const tabKeys = useMemo(() => tabItems.map((t) => t.key), [tabItems]);
  const activeTabKey = tabKeys.includes(tableContentActiveTab)
    ? tableContentActiveTab
    : (tabKeys[0] ?? "structure");

  useEffect(() => {
    if (!selectedDatabase || !selectedTable) return;
    if (!tabKeys.includes(tableContentActiveTab)) {
      setTableContentActiveTab(tabKeys[0] ?? "structure");
    }
  }, [
    selectedDatabase,
    selectedTable,
    tabKeys,
    tableContentActiveTab,
    setTableContentActiveTab,
  ]);

  if (!selectedDatabase || !selectedTable) {
    return null;
  }

  const tableDisplayName = `${selectedDatabase}.${selectedTable}`;

  if (!metadataReady) {
    const error =
      metadataError?.scope === metadataScope ? metadataError.message : null;
    return (
      <div className="p-6">
        {error ? (
          <Alert variant="destructive" title={`无法加载 ${tableDisplayName}`}>
            <div>{error}</div>
            <Button
              variant="outline"
              size="compact-sm"
              className="my-1"
              onClick={() => {
                setMetadataError(null);
                setMetadataRetry((value) => value + 1);
              }}
            >
              重试
            </Button>
          </Alert>
        ) : (
          <LoadingIndicator label={`正在加载 ${tableDisplayName}`} />
        )}
      </div>
    );
  }

  return (
    <div className="table-content-shell">
      <ContentTabs
        key={tableScopeKey}
        tabs={tabItems}
        activeKey={activeTabKey}
        onChange={setTableContentActiveTab}
        title={tableDisplayName}
      />
    </div>
  );
}
