import type { CommandDefinition } from "../../lib/types";

interface CommandSuggestionsProps {
  suggestions: CommandDefinition[];
  activeIndex: number;
  onSelect: (command: CommandDefinition) => void;
}

export function filterCommandCatalog(
  command: string,
  catalog: CommandDefinition[],
  cursor = command.length,
): CommandDefinition[] {
  const firstLine = currentCommandLine(command, cursor).text.trim();
  if (firstLine.length === 0 || /\s/.test(firstLine)) {
    return [];
  }
  const prefix = firstLine.toUpperCase();
  return catalog
    .filter((item) => item.name.toUpperCase().startsWith(prefix))
    .slice(0, 6);
}

export function currentCommandLine(command: string, cursor: number) {
  const position = Math.max(0, Math.min(cursor, command.length));
  const start = position === 0 ? 0 : command.lastIndexOf("\n", position - 1) + 1;
  const nextLine = command.indexOf("\n", position);
  const end = nextLine < 0 ? command.length : nextLine;
  return { start, end, text: command.slice(start, end) };
}

export function currentCommandDefinition(command: string, cursor: number, catalog: CommandDefinition[]) {
  const line = currentCommandLine(command, cursor).text.trim();
  if (/^(#|\/\/)/.test(line)) return undefined;
  const normalized = line.toUpperCase();
  return catalog
    .filter((item) => normalized === item.name || normalized.startsWith(`${item.name} `))
    .sort((left, right) => right.name.length - left.name.length)[0];
}

export function CommandParameterHelp({ command }: { command?: CommandDefinition }) {
  if (!command) return null;
  return (
    <section aria-label="当前命令参数" className="mt-3 max-h-[230px] overflow-auto rounded-sm border border-border p-3 text-xs leading-relaxed [overflow-wrap:anywhere] [&_dd]:ml-3 [&_dd]:text-muted-foreground [&_dl]:my-2">
      <strong>{command.name}</strong> · {command.summary}
      <p><code>{command.name} {command.arguments.map((argument) =>
        argument.required ? `<${argument.name}>` : `[${argument.name}]`,
      ).join(" ")}</code></p>
      {command.arguments.length > 0 ? <dl>
        {command.arguments.map((argument) => <div key={argument.name}>
          <dt><code>{argument.name}</code> · {argument.required ? "必填" : "可选"}</dt>
          <dd>{argument.hint}</dd>
        </div>)}
      </dl> : <p>无必填参数。</p>}
      <small>本地目录仅提供语法帮助，实际可用性取决于服务器版本和模块。</small>
    </section>
  );
}

export function CommandSuggestions({
  suggestions,
  activeIndex,
  onSelect,
}: CommandSuggestionsProps) {
  if (suggestions.length === 0) {
    return null;
  }

  return (
    <ul className="mb-0 mt-2 grid max-h-[190px] list-none gap-1 overflow-y-auto p-0" role="listbox" aria-label="命令提示">
      {suggestions.map((suggestion, index) => (
        <li
          key={suggestion.name}
          role="option"
          aria-selected={index === activeIndex}
          className="flex min-h-[34px] cursor-pointer items-center justify-between gap-3 rounded-sm border border-transparent bg-surface-muted px-2.5 py-1.5 text-[11px] text-muted-foreground hover:border-primary hover:bg-accent hover:text-foreground aria-selected:border-primary aria-selected:bg-accent aria-selected:text-foreground"
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => onSelect(suggestion)}
        >
          <strong className="font-mono text-primary">{suggestion.name}</strong>
          <span className="truncate">{suggestion.summary}</span>
        </li>
      ))}
    </ul>
  );
}

export default CommandSuggestions;
