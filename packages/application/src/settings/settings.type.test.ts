/** Type-level tests (T layer): the typed settings API and the public surface of the module. */
import { describe, expect, expectTypeOf, it } from 'vitest';

import type { AsyncResult } from '@git-averse/kernel';

import type {
  CommitTemplate,
  DetectedEditor,
  Notification,
  NotificationRoute,
  NotificationSeverity,
  Profile,
  ResolvedSetting,
  SettingKey,
  SettingValue,
  ToolKind,
  ToolSelection,
  EditorDetector,
  NotificationService,
  ProfileService,
  SettingsService,
} from './index.js';

describe('typed settings', () => {
  it('SettingValue maps each key to its value type', () => {
    expectTypeOf<SettingValue<'ui.theme'>>().toEqualTypeOf<string>();
    expectTypeOf<SettingValue<'ui.themeSync'>>().toEqualTypeOf<boolean>();
    expectTypeOf<SettingValue<'ui.avatars'>>().toEqualTypeOf<'avatars' | 'initials'>();
    expectTypeOf<SettingValue<'tools.editor'>>().toEqualTypeOf<ToolSelection>();
    expectTypeOf<SettingValue<'commit.templates'>>().toEqualTypeOf<readonly CommitTemplate[]>();
    expectTypeOf<SettingValue<'commit.defaultTemplateId'>>().toEqualTypeOf<string | null>();
    expectTypeOf<SettingValue<'notifications.routes'>>().toEqualTypeOf<
      Readonly<Record<NotificationSeverity, NotificationRoute>>
    >();
  });

  it('get returns the value type and set takes it', () => {
    expectTypeOf<SettingsService['get']>().toBeFunction();
    expectTypeOf<ReturnType<SettingsService['getResolved']>>().toEqualTypeOf<
      ResolvedSetting<SettingKey>
    >();
    // Never called: the lambdas only exist to be type-checked.
    const reads = (s: SettingsService) => ({
      theme: s.get('ui.theme'),
      window: s.get('notifications.dedupeWindowMs'),
      saved: s.set('ui.themeSync', true),
    });
    expect(reads).toBeTypeOf('function');
    expectTypeOf<ReturnType<typeof reads>>().toEqualTypeOf<{
      theme: string;
      window: number;
      saved: AsyncResult<void>;
    }>();
    const misuse = async (s: SettingsService): Promise<void> => {
      // @ts-expect-error a boolean setting rejects a string
      await s.set('ui.themeSync', 'yes');
      // @ts-expect-error unknown keys are rejected
      s.get('ui.unknown');
    };
    expect(misuse).toBeTypeOf('function');
  });

  it('exposes the interfaces of the plan', () => {
    expectTypeOf<ProfileService['list']>().returns.toEqualTypeOf<readonly Profile[]>();
    expectTypeOf<ProfileService['switch']>().returns.toEqualTypeOf<AsyncResult<Profile>>();
    expectTypeOf<EditorDetector['detect']>().returns.toEqualTypeOf<
      AsyncResult<readonly DetectedEditor[]>
    >();
    expectTypeOf<NotificationService['notify']>().parameters.toEqualTypeOf<[Notification]>();
    expectTypeOf<ReturnType<NotificationService['notify']>>().toBeVoid();
    expectTypeOf<ToolKind>().toEqualTypeOf<
      'diff' | 'merge' | 'editor' | 'terminal' | 'fileManager'
    >();
  });
});
