import { DbWorkspace } from "./DbWorkspace";
import { useThemeStore } from "./stores/themeStore";

/**
 * 兼容迁移自 db-connect 的组件测试入口（AppLazyFeatures / AppStateSubscriptions / CloseLastTabOverview）。
 */
function App() {
  const mode = useThemeStore((s) => s.mode);
  return <DbWorkspace active={true} theme={mode} />;
}

export default App;
