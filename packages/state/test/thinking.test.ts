import type { ChatMessage, ModelInfo } from '@mitsuro/api';
import {
  cycleThinkingLevel,
  normalizeThinkingLevel,
  supportsFastMode,
} from '../src/session/thinking.ts';
import { applyLivePartialAssistant } from '../src/session/transient.ts';

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals(actual: unknown, expected: unknown, message: string) {
  if (!Object.is(actual, expected)) {
    throw new Error(`${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`);
  }
}

const model: ModelInfo = {
  id: 'claude-test',
  display_name: 'Claude Test',
  provider: 'Anthropic',
  context_window: 200_000,
  max_output: 32_000,
  supports_thinking: true,
  supported_reasoning_levels: ['low', 'medium', 'high', 'max'],
  default_reasoning_level: 'medium',
  reasoning_is_mandatory: false,
  supports_fast_mode: false,
  fast_mode: null,
  supports_tools: true,
  supports_vision: true,
};

Deno.test('state reasoning helpers honor selected model capabilities', () => {
  assertEquals(
    normalizeThinkingLevel('ultra', model),
    'medium',
    'unsupported levels should clamp to the model default',
  );
  assertEquals(
    cycleThinkingLevel('high', model),
    'max',
    'state cycle should follow the advertised order',
  );
  assertEquals(
    supportsFastMode(model),
    false,
    'explicit model capability should override provider inference',
  );
  assertEquals(
    normalizeThinkingLevel('high', null),
    'high',
    'null/unloaded model must not clamp saved high thinking down to medium',
  );
});

Deno.test('applyLivePartialAssistant upgrades persisted pending tools in place instead of duplicating', () => {
  const persisted: ChatMessage[] = [
    { id: 'u1', role: 'user', content: 'Export APK' },
    {
      id: 'a1',
      role: 'assistant',
      content: '',
      toolCalls: [
        { id: 'call_1', name: 'bash', arguments: { command: 'godot --export-debug Android' }, status: 'pending' },
      ],
      renderParts: [{ type: 'tool', id: 'tool-call_1', toolCallId: 'call_1' }],
    },
  ];

  const merged = applyLivePartialAssistant(
    persisted,
    {
      text: '',
      thinking: '',
      citations: [],
      tool_calls: [
        { id: 'call_1', name: 'bash', arguments: { value: { command: 'godot --export-debug Android' } } },
      ],
    },
    'tool_executing',
  );

  assertEquals(merged.length, 2, 'must not append a duplicate live_partial bubble for persisted tools');
  assertEquals(merged[1]?.toolCalls?.length, 1, 'persisted message keeps exactly 1 tool call');
  assertEquals(merged[1]?.toolCalls?.[0]?.status, 'running', 'persisted pending call upgrades to running in place');
});
