// 请求定义、响应和流历史共用写队列。网络等待不占用队列，备份只等待已经提交的写任务。
let tail = Promise.resolve();
let generation = 0;
let paused = false;
export const requestWritesPaused = () => paused;

export function enqueueRequestWrite<T>(write: () => Promise<T>, discarded: T): Promise<T> {
  const version = generation;
  const task = tail.then(() => version === generation ? write() : discarded);
  tail = task.then(() => {}, () => {});
  return task;
}

/** 在备份读取或替换 SQLite 期间，迟到的网络回调只能排在恢复函数之后。 */
export async function pauseRequestWrites(): Promise<() => void> {
  const pending = tail;
  let resume!: () => void;
  tail = new Promise<void>(resolve => { resume = resolve; });
  await pending;
  paused = true;
  return () => {
    paused = false;
    resume();
  };
}

export function discardPendingRequestWrites() {
  generation++;
}
