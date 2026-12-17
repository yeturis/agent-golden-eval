export declare class GoldenEval {
  constructor(executable?: string);
  init(agentId: string, options?: { endpoint?: string; serviceName?: string; store?: string; output?: string }): Record<string, unknown>;
  health(url?: string): Record<string, unknown>;
  evaluate(store: string, kit?: string, judgeCommand?: string): unknown[];
  ingest(input: string, store: string): string;
  bundle(store: string): Record<string, unknown>;
  cluster(store: string): unknown[];
  snapshot(store: string): string;
  daily(store: string): Record<string, unknown>;
  graduate(store: string): Record<string, unknown>;
  exportDag(store: string): string;
}
