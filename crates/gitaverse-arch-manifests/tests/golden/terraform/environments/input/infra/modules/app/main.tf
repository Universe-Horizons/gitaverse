# The shop's application stack, called once per environment.
variable "db_password" {
  type      = string
  sensitive = true
  default   = "placeholder-value"
}

variable "cache_engine" {
  default = "redis"
}

resource "aws_ecs_service" "api" {
  name            = "shop-api"
  desired_count   = 2
  launch_type     = "FARGATE"

  network_configuration {
    subnets = var.subnets
  }

  dynamic "load_balancer" {
    for_each = var.target_groups
    content {
      container_name = "api"
      container_port = 8080
    }
  }
}

resource "aws_db_instance" "main" {
  engine         = "postgres"
  engine_version = "16.3"
  password       = var.db_password
}

resource "aws_elasticache_cluster" "cache" {
  engine = var.cache_engine
}

resource "aws_s3_bucket" "assets" {
  bucket = "shop-assets-${var.environment}"
}

resource "aws_sqs_queue" "jobs" {
  name = "shop-jobs"
}

resource "aws_iam_policy" "jobs" {
  policy = <<-EOT
    {
      "Statement": [{ "Effect": "Allow", "Resource": "}" }]
    }
  EOT
}
