import { commands } from "../../../../ipc/bindings";
import type { CommandResult } from "../../lib/types";

export interface CliSessionInput { connection_id: string; session_id: string }
export interface CliCommandInput extends CliSessionInput { command: string }
export interface CliReply {
  result: CommandResult | null;
  error_code: string | null;
  session_closed: boolean;
  truncated: boolean;
}
export async function openCliSession(input: CliSessionInput): Promise<void> { await commands.openCliSession(input); }
export function executeCliCommand(input: CliCommandInput): Promise<CliReply> { return commands.executeCliCommand(input); }
export async function closeCliSession(input: CliSessionInput): Promise<void> { await commands.closeCliSession(input); }
