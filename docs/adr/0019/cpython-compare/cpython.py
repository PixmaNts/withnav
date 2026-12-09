"""Prints CPython's tree of each input line in the N0 probe's S-expression form."""
import ast, json, sys
from functools import reduce
OPS = {ast.Add: "Add", ast.Sub: "Sub", ast.Mult: "Mul", ast.Div: "Div", ast.FloorDiv: "FloorDiv", ast.Mod: "Mod",
       ast.Eq: "Eq", ast.NotEq: "NotEq", ast.Lt: "Lt", ast.LtE: "LtE", ast.Gt: "Gt", ast.GtE: "GtE",
       ast.In: "In", ast.NotIn: "NotIn", ast.Is: "Is", ast.IsNot: "IsNot", ast.And: "And", ast.Or: "Or"}
BUILTINS = {"len": "Len", "abs": "Abs", "round": "Round", "str": "Str", "int": "Int"}
METHODS = {"lower": "Lower", "upper": "Upper", "startswith": "StartsWith", "endswith": "EndsWith"}
DATES = {"day": "DatesDay", "days_between": "DatesDaysBetween", "weekday": "DatesWeekday", "hour": "DatesHour"}
def d(n):
    t = type(n)
    if t is ast.Constant:
        v = n.value
        if v is None or isinstance(v, bool): return repr(v)
        if isinstance(v, int): return str(v)
        if isinstance(v, str): return json.dumps(v, ensure_ascii=False)
        raise ValueError("constant " + repr(v))
    if t is ast.Name: return f"(name {n.id})"
    if t is ast.Attribute: return f"(attr {d(n.value)} {n.attr})"
    if t is ast.Subscript: return f"(index {d(n.value)} {d(n.slice)})"
    if t is ast.UnaryOp:
        return f"(neg {d(n.operand)})" if isinstance(n.op, ast.USub) else f"(not {d(n.operand)})" if isinstance(n.op, ast.Not) else _bad(n)
    if t is ast.BinOp: return f"({OPS[type(n.op)]} {d(n.left)} {d(n.right)})"
    if t is ast.BoolOp:
        return reduce(lambda a, b: f"({OPS[type(n.op)]} {a} {b})", map(d, n.values[1:]), d(n.values[0]))
    if t is ast.Compare:
        return "(cmp " + d(n.left) + "".join(f" {OPS[type(o)]} {d(c)}" for o, c in zip(n.ops, n.comparators)) + ")"
    if t is ast.IfExp: return f"(if {d(n.test)} {d(n.body)} {d(n.orelse)})"
    if t is ast.List: return "(list" + "".join(" " + d(e) for e in n.elts) + ")"
    if t is ast.Call:
        f = n.func
        if n.keywords: _bad(n.keywords[0])
        if isinstance(f, ast.Name) and f.id in ("any", "all") and len(n.args) == 1 and isinstance(n.args[0], ast.GeneratorExp):
            g = n.args[0]
            if len(g.generators) != 1 or g.generators[0].ifs or g.generators[0].is_async: _bad(g)
            c = g.generators[0]
            return f"({f.id} {d(g.elt)} {c.target.id} {d(c.iter)})"
        if isinstance(f, ast.Name): name, recv = BUILTINS[f.id], []
        elif isinstance(f.value, ast.Name) and f.value.id == "dates": name, recv = DATES[f.attr], []
        else: name, recv = METHODS[f.attr], [f.value]
        return f"(call {name}" + "".join(" " + d(x) for x in recv + n.args) + ")"
    return _bad(n)
def _bad(n): raise ValueError("unmapped " + type(n).__name__)
for line in open(sys.argv[1]):
    text = json.loads(line)
    try:
        tree = ast.parse(text, mode="eval")
    except SyntaxError as e:
        print("SYNTAXERROR\t" + type(e).__name__); continue
    try: print("TREE\t" + d(tree.body))
    except (ValueError, KeyError, AttributeError) as e: print("OUTSIDE\t" + str(e))
