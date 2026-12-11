# The application's cloud resources, the same in every environment.

variable "environment" {
  type = string
}

resource "aws_db_instance" "main" {
  identifier                  = "shop-${var.environment}"
  engine                      = "mysql"
  engine_version              = "8.0"
  instance_class              = "db.t4g.micro"
  allocated_storage           = 20
  manage_master_user_password = true
}

resource "aws_s3_bucket" "uploads" {
  bucket = "shop-uploads-${var.environment}"
}

resource "aws_sqs_queue" "jobs" {
  name = "shop-jobs-${var.environment}"
}

resource "aws_ecs_cluster" "main" {
  name = "shop-${var.environment}"
}

resource "aws_ecs_service" "api" {
  name          = "api"
  cluster       = aws_ecs_cluster.main.id
  desired_count = 2
}
