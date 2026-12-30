if __package__:
    from .effect_runner import generate, run_script, validate
else:
    from effect_runner import generate, run_script, validate


def tesseract(bb, **params):
    validate(params, "out", {
        str: "source texture bone", dict: "model", float: "period depth",
        int: "steps", list: "breaks phase_degrees"
    })
    if ("source" in params) == ("model" in params):
        raise RuntimeError("Choose source or model")
    if "source" in params:
        params["model"] = bb.call("model_read", source=params.pop("source"))["model"]
    return generate(bb, "tesseract", params)


if __name__ == "__main__":
    run_script(tesseract)
