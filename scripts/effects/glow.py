if __package__:
    from .effect_runner import generate, run_script, validate
else:
    from effect_runner import generate, run_script, validate


def glow(bb, **params):
    validate(params, "source texture animations bone animation radius out", {
        str: "source texture animations bone animation rest color accent mask",
        float: "radius gain pad_y", int: "sparks", bool: "edges"
    })
    for path, field in (("source", "model"), ("animations", "clips")):
        params[field] = bb.call("model_read", source=params.pop(path))["model"]
    return generate(bb, "glow", params)


if __name__ == "__main__":
    run_script(glow)
