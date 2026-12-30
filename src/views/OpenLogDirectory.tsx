import { useState } from "react";
import { commands } from "../ipc/bindings";

/** “打开日志目录”按钮。目录由后端固定，失败原因显示在按钮下方。 */
export function OpenLogDirectory() {
  const [error, setError] = useState("");
  const open = async () => {
    setError("");
    try {
      await commands.openLogDirectory();
    } catch (reason) {
      setError(String(reason));
    }
  };
  return (
    <div className="open-logs">
      <button type="button" className="btn" onClick={() => void open()}>打开日志目录</button>
      <p role="status">{error}</p>
    </div>
  );
}
