import { useRef, useState, type ReactNode, type Ref } from "react";
import { getAppVersion } from "../utils/appVersion";
import { FEATURE_TOPICS, shortcutRows, type FeatureTopic } from "./featureTopics";
import { OpenLogDirectory } from "./OpenLogDirectory";
import { isMacPlatform } from "./platform";
import { handleTabKeys } from "./tabKeys";
import { useHostDialog, type HostDialogHandle } from "./useHostDialog";

export function FeatureIntroDialog({ ref }: { ref: Ref<HostDialogHandle> }) {
  const [selected, setSelected] = useState(0);
  const firstTab = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const select = (index: number) => {
    setSelected(index);
    if (panel.current) panel.current.scrollTop = 0;
  };
  const { close, dialogProps } = useHostDialog(ref, {
    reset: () => select(0),
    focus: () => firstTab.current?.focus(),
  });
  const topic = FEATURE_TOPICS[selected];

  return (
    <dialog {...dialogProps} id="introDialog" className="app-dialog intro-dialog" aria-labelledby="introTitle">
      <header className="app-dialog-header">
        <h2 id="introTitle">功能介绍</h2>
        <span id="introVersion" className="intro-version">{`v${getAppVersion()}`}</span>
        <button type="button" className="icon-btn app-dialog-close" id="introClose" aria-label="关闭功能介绍" onClick={close}>×</button>
      </header>
      <div id="introTabs" className="cs-segmented app-dialog-tabs" role="tablist" aria-label="功能分类">
        {FEATURE_TOPICS.map(({ id, label }, index) => (
          <button
            key={id}
            ref={index === 0 ? firstTab : undefined}
            type="button"
            id={`introTab-${id}`}
            role="tab"
            aria-controls="introPanel"
            aria-selected={index === selected}
            tabIndex={index === selected ? 0 : -1}
            data-ws={id === "common" ? undefined : id}
            onClick={() => select(index)}
            onKeyDown={(event) => handleTabKeys(event, index, select)}
          >
            {id !== "common" && <span className="dot ws-dot" aria-hidden="true" />}
            {label}
          </button>
        ))}
      </div>
      <div ref={panel} id="introPanel" className="intro-panel" role="tabpanel" tabIndex={0} aria-labelledby={`introTab-${topic.id}`}>
        <TopicContent key={topic.id} topic={topic} />
      </div>
    </dialog>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return <section className="intro-section"><h3>{title}</h3>{children}</section>;
}

function TopicContent({ topic }: { topic: FeatureTopic }) {
  return (
    <>
      <p className="intro-summary">{topic.summary}</p>
      {topic.sections.map(({ title, items }) => (
        <Section key={title} title={title}>
          <ul>{items.map((item) => <li key={item}>{item}</li>)}</ul>
        </Section>
      ))}
      {topic.id === "common" && (
        <>
          <Section title="常用快捷键">
            <dl className="intro-shortcuts">
              {shortcutRows(isMacPlatform()).flatMap(([keys, description]) => [
                <dt key={keys}><kbd className="kbd">{keys}</kbd></dt>,
                <dd key={`${keys}:说明`}>{description}</dd>,
              ])}
            </dl>
          </Section>
          <Section title="运行日志">
            <div className="intro-logs">
              <p>应用异常退出或启动失败时，可查看本机日志。已知格式的凭据会自动隐去，但仍可能包含主机名、用户名和路径，发送给他人前请先检查。</p>
              <OpenLogDirectory />
            </div>
          </Section>
        </>
      )}
    </>
  );
}
