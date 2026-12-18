from django.urls import include, path, re_path

from orders import views

urlpatterns = [
    path("", views.home),
    path("orders/<int:pk>/", views.order_detail),
    re_path(r"^webhooks/stripe/$", views.stripe_webhook),
    path("api/", include("orders.urls")),
]
