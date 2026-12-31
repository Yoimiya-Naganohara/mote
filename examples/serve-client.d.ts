import type {
  CancelledResponse,
  ContextResponse,
  DeletedResponse,
  DoneResponse,
  ExportResponse,
  HelloResponse,
  ReloadedResponse,
  RenamedResponse,
  ServeEvent,
  SessionsResponse,
  ToolsResponse,
} from './serve-protocol.generated';

export type {
  CancelledResponse,
  ContextResponse,
  DeletedResponse,
  DoneResponse,
  ErrorResponse,
  ExportResponse,
  HelloResponse,
  ReloadedResponse,
  RenamedResponse,
  ServeEvent,
  ServeMessage,
  ServeRequest,
  ServeResponse,
  SessionsResponse,
  ToolsResponse,
} from './serve-protocol.generated';

export type MoteEvent = ServeEvent;

export interface SessionDetail {
  id: string;
  title?: string | null;
  updated_at: number;
  message_count: number;
}

export interface ClientOptions {
  exe?: string;
  cwd?: string;
  env?: Record<string, string>;
}

export interface SendOptions {
  onEvent?: (event: MoteEvent) => void;
  signal?: AbortSignal;
}

export class MoteClient {
  constructor(options?: ClientOptions);
  hello(): Promise<HelloResponse>;
  listSessions(): Promise<SessionsResponse>;
  listTools(): Promise<ToolsResponse>;
  inspect(session: string, prompt?: string): Promise<ContextResponse>;
  send(session: string, text: string, options?: SendOptions): Promise<DoneResponse>;
  cancel(filters?: { target?: number; session?: string }): Promise<CancelledResponse>;
  rename(session: string, options: { title?: string; newSession?: string }): Promise<RenamedResponse>;
  deleteSession(session: string): Promise<DeletedResponse>;
  exportSession(session: string): Promise<ExportResponse>;
  mount(dir: string): Promise<ReloadedResponse>;
  unmount(dir: string): Promise<ReloadedResponse>;
  reload(): Promise<ReloadedResponse>;
  close(): Promise<void>;
}
