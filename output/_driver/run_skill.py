"""Driver: skill-seeker video->skill for Nebulb 2 (equivalent of MCP scrape_video).

Replicates what scrape_video_tool does in-process:
    get_converter("video", config).run()

Untrusted-data layout (per RTK/CLAUDE.md rules):
  - driver (this script):  C:\\proyectos\\nebula\\output\\_driver
  - workdir / cwd:         C:\\proyectos\\nebula\\output\\_work   (empty, receives downloads)
  - generated skill:       C:\\proyectos\\nebula\\output\\skills
"""
import sys
import os
import logging
import traceback

REPO_SRC = r"C:\programas\utilidades\Skill_Seekers\src"
sys.path.insert(0, REPO_SRC)

logging.basicConfig(
    level=logging.INFO,
    format="%(levelname)s %(name)s: %(message)s",
)


def main() -> int:
    from skill_seekers.cli.skill_converter import get_converter

    config = {
        "url": "https://www.youtube.com/watch?v=sD8gnHBycY0",
        "name": "nebulb",
        "description": (
            "Funcionamiento de Nebulb 2 (astrofotografia, Qt6/QML): importacion RAW, "
            "calibracion, apilado sky/trails, revelado y mascara. Especificacion funcional "
            "para el clon Nebula en Rust (eframe/WGSL)."
        ),
        "languages": "es,en",
        "output_dir": r"C:\proyectos\nebula\output\skills",
        "visual": False,
    }
    converter = get_converter("video", config)
    return converter.run()


if __name__ == "__main__":
    print("cwd:", os.getcwd(), file=sys.stderr)
    try:
        rc = main()
    except Exception:
        traceback.print_exc()
        rc = 1
    print("EXIT_CODE:", rc)
    sys.exit(rc)