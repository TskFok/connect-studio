import { commands } from "../../../../ipc/bindings";
import type {
  CliCommandInput,
  CliReply_Serialize,
  CliSessionInput,
} from "../../../../ipc/bindings";

export type {
  CliSessionInput,
  CliCommandInput,
} from "../../../../ipc/bindings";

export type CliReply = CliReply_Serialize;

export async function openCliSession(input: CliSessionInput): Promise<void> { await commands.openCliSession(input); }
export function executeCliCommand(input: CliCommandInput): Promise<CliReply> { return commands.executeCliCommand(input); }
export async function closeCliSession(input: CliSessionInput): Promise<void> { await commands.closeCliSession(input); }
