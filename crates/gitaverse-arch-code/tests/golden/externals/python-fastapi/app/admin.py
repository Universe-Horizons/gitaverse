from flask import Blueprint

admin = Blueprint("admin", __name__, url_prefix="/admin")


@admin.route("/reports", methods=["GET", "POST"])
def reports():
    return "ok"


@admin.route("/ping")
def ping():
    return "pong"
