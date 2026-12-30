if __package__:
    from .effect_runner import generate, run_script, validate
else:
    from effect_runner import generate, run_script, validate


def geodesic_shell(bb, **params):
    validate(params, "radius out", {
        str: "contact_color color accent frame_color", int: "detail", list: "center",
        float: "radius strut glass spin_period spin_tilt contact_angle"
    })
    return generate(bb, "geodesic_shell", params)


if __name__ == "__main__":
    run_script(geodesic_shell)
