from setuptools import setup, find_packages

setup(
    name="report-tool",
    version="2.1.0",
    packages=find_packages(),
    install_requires=[
        "click>=8.1",
        'sqlalchemy>=2.0',
        "google-cloud-storage",
    ],
    tests_require=["pytest"],
    entry_points={
        "console_scripts": [
            "report = report_tool.cli:main",
            "report-admin=report_tool.admin:main",
        ],
    },
)
