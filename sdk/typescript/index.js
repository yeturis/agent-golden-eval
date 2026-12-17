const { execFileSync } = require("node:child_process");

class GoldenEval {
  constructor(executable = "agent-golden-eval") {
    this.executable = executable;
  }

  run(...args) {
    return execFileSync(this.executable, args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  }

  evaluate(store, kit, judgeCommand) {
    const args = ["evaluate", "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    if (judgeCommand !== undefined) args.push("--judge-command", judgeCommand);
    return JSON.parse(this.run(...args));
  }

  init(agentId, options = {}) {
    const args = [
      "init",
      "--agent-id", agentId,
      "--out", options.output ?? "eval-kit.yaml",
      "--store", options.store ?? ".golden-store",
    ];
    if (options.endpoint !== undefined) args.push("--endpoint", options.endpoint);
    if (options.serviceName !== undefined) args.push("--service-name", options.serviceName);
    return JSON.parse(this.run(...args));
  }

  health(url = "http://127.0.0.1:4318/health") {
    return JSON.parse(this.run("health", "--url", url));
  }

  ingest(input, store, kit) {
    const args = ["ingest", "--input", input, "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    return this.run(...args);
  }

  bundle(store, kit) {
    const args = ["bundle", "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    return JSON.parse(this.run(...args));
  }

  cluster(store, kit) {
    const args = ["cluster", "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    return JSON.parse(this.run(...args));
  }

  snapshot(store, kit) {
    const args = ["snapshot", "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    return this.run(...args);
  }

  daily(store, kit) {
    const args = ["daily", "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    return JSON.parse(this.run(...args));
  }

  graduate(store, kit) {
    const args = ["graduate", "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    return JSON.parse(this.run(...args));
  }

  exportDag(store, kit) {
    const args = ["export-dag", "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    return this.run(...args);
  }

  purge(store, beforeDays = 30) {
    return this.run("purge", "--store", store, "--before-days", String(beforeDays));
  }

  benchmark(cases = 500) {
    return JSON.parse(this.run("benchmark", "--cases", String(cases)));
  }
}

module.exports = { GoldenEval };
