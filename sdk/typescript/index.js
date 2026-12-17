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

  ingest(input, store) {
    return this.run("ingest", "--input", input, "--store", store);
  }

  bundle(store) {
    return JSON.parse(this.run("bundle", "--store", store));
  }

  cluster(store) {
    return JSON.parse(this.run("cluster", "--store", store));
  }

  snapshot(store) {
    return this.run("snapshot", "--store", store);
  }

  daily(store) {
    return JSON.parse(this.run("daily", "--store", store));
  }

  graduate(store) {
    return JSON.parse(this.run("graduate", "--store", store));
  }

  exportDag(store) {
    return this.run("export-dag", "--store", store);
  }
}

module.exports = { GoldenEval };
