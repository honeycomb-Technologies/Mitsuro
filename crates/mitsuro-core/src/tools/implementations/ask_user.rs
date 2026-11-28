//! AskUserQuestion tool - Interactive user prompts
//!
//! This tool allows Claude to ask the user clarifying questions with
//! multiple choice options. It's intercepted in the UI layer (streaming.rs)
//! and never actually executes here - the UI handles showing the prompt
//! and sending the tool result back.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::tools::registry::Tool;
use crate::tools::{ToolContext, ToolResult};

pub struct AskUserQuestionTool;

#[async_trait]
impl Tool for AskUserQuestionTool {
    fn name(&self) -> &str {
        "AskUserQuestion"
    }

    fn description(&self) -> &str {
        "Ask blocking questions and present 2-4 options when useful."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "questions": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "header": {
                                "type": "string",
                                "description": "Short title (max 20 characters)"
                            },
                            "question": {
                                "type": "string"
                            },
                            "options": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": {
                                            "type": "string"
                                        },
                                        "description": {
                                            "type": "string"
                                        }
                                    },
                                    "required": ["label"],
                                    "additionalProperties": false
                                }
                            },
                            "multiSelect": {
                                "type": "boolean",
                                "description": "Allow multiple selections"
                            }
                        },
                        "required": ["header", "question", "options"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["questions"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, _params: Value, _ctx: &ToolContext) -> ToolResult {
        // This tool is intercepted in streaming.rs and handled by the UI.
        // If we get here, something went wrong with the interception.
        ToolResult::error("AskUserQuestion should be handled by UI layer, not executed directly")
    }
}
