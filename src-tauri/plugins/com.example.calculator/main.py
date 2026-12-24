"""Calculator plugin for the launcher (JSON-over-stdio, one JSON object per line).

Expressions are parsed with `ast` and evaluated by a small whitelist-based
interpreter. Python's `eval` is never used: it is not a safe way to run
untrusted text, even with empty builtins.
"""

import ast
import json
import operator
import sys

MAX_EXPRESSION_LENGTH = 200
MAX_EXPONENT = 1000
MAX_ABS_VALUE = 10 ** 300

BINARY_OPERATORS = {
    ast.Add: operator.add,
    ast.Sub: operator.sub,
    ast.Mult: operator.mul,
    ast.Div: operator.truediv,
    ast.FloorDiv: operator.floordiv,
    ast.Mod: operator.mod,
    ast.Pow: operator.pow,
}
UNARY_OPERATORS = {ast.UAdd: operator.pos, ast.USub: operator.neg}


def evaluate(node):
    if isinstance(node, ast.Expression):
        return evaluate(node.body)
    if isinstance(node, ast.Constant) and type(node.value) in (int, float):
        return node.value
    if isinstance(node, ast.UnaryOp) and type(node.op) in UNARY_OPERATORS:
        return UNARY_OPERATORS[type(node.op)](evaluate(node.operand))
    if isinstance(node, ast.BinOp) and type(node.op) in BINARY_OPERATORS:
        left, right = evaluate(node.left), evaluate(node.right)
        if isinstance(node.op, ast.Pow) and abs(right) > MAX_EXPONENT:
            raise ValueError("exponent too large")
        result = BINARY_OPERATORS[type(node.op)](left, right)
        if abs(result) > MAX_ABS_VALUE:
            raise ValueError("result too large")
        return result
    raise ValueError("unsupported expression")


def calculate(expression):
    if len(expression) > MAX_EXPRESSION_LENGTH:
        raise ValueError("expression too long")
    return evaluate(ast.parse(expression, mode="eval"))


def format_number(value):
    if isinstance(value, float):
        if value != value or value in (float("inf"), float("-inf")):
            raise ValueError("not a finite number")
        if value.is_integer() and abs(value) < 1e15:
            return str(int(value))
        return format(value, ".12g")
    return str(value)


def strip_trigger(query, trigger):
    if trigger and query.startswith(trigger):
        query = query[len(trigger):]
    return query.strip()


def handle_initialize(params):
    return {
        "name": "Calculator",
        "version": "1.0.0",
        "methods": ["launcher.query", "launcher.execute"],
        "triggers": ["=", "calc", "math"],
        "max_results": 5,
        "timeout_ms": 15000,
    }


def handle_query(params):
    expression = strip_trigger(params.get("query", ""), params.get("trigger"))
    if not expression:
        return {"items": []}
    try:
        text = format_number(calculate(expression))
    except (ValueError, SyntaxError, ZeroDivisionError, OverflowError, RecursionError):
        return {"items": []}
    return {
        "items": [
            {
                "id": "calc:" + expression,
                "title": expression + " = " + text,
                "subtitle": "Calculator · press Enter to copy",
                "icon": "builtin:calculator",
                "preview": text,
                "score": 0.97,
                "keywords": [expression, text],
                "action": {"type": "copy_text", "value": text},
            }
        ]
    }


def handle_execute(params):
    return {"ok": True}


HANDLERS = {
    "launcher.initialize": handle_initialize,
    "launcher.query": handle_query,
    "launcher.execute": handle_execute,
}


def reply(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            request = json.loads(line)
            seq = request.get("seq")
            method = request.get("method")
            params = request.get("params") or {}
        except (ValueError, AttributeError):
            reply({"seq": None, "ok": False, "error": {"code": -32700, "message": "Parse error"}})
            continue

        if method == "launcher.shutdown":
            return
        handler = HANDLERS.get(method)
        if handler is None:
            reply({"seq": seq, "ok": False, "error": {"code": -32601, "message": "Method not found"}})
            continue
        try:
            reply({"seq": seq, "ok": True, "result": handler(params)})
        except Exception as error:  # a plugin must never die on a bad request
            reply({"seq": seq, "ok": False, "error": {"code": -32603, "message": str(error)}})


if __name__ == "__main__":
    main()
