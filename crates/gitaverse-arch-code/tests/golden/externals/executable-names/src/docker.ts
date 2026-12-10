import { join } from 'node:path';

// 'kubectl.exe' in a comment names nothing.
export const dockerPath = (dir: string): string => join(dir, 'Docker.exe');
